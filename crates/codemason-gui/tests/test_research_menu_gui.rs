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
    ADVANCED_LABEL, CANCEL_CREATE, NAME_LABEL, OK_CREATE, RESEARCH_CREATE_TITLE, TOPIC_LABEL,
    is_open as create_open,
};
use codemason_gui::dialogs::research_list as list_dialog;
use codemason_gui::dialogs::research_list::{
    ARCHIVE_LABEL, CLOSE_LIST, CONFIRM_LABEL, CONTINUE_LABEL, DELETE_LABEL, FOLLOW_UP_LABEL,
    MORE_LABEL, NOTHING_TO_SHOW, READING, RESEARCH_LIST_TITLE, SEARCH_LABEL, SHOW_ARCHIVED_LABEL,
    SORT_BY_LABEL, UNARCHIVE_LABEL, UPDATE_LABEL, VIEW_LABEL, is_open as list_open,
};
use codemason_gui::dialogs::research_view::RESEARCH_VIEW_TITLE;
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

/// Open the Research tab's List dialog and wait for the rows it reads.
///
/// The click is stepped rather than run to rest: the reading state animates its
/// progress bar, so the window keeps asking for frames until the rows land.
fn open_list(harness: &mut Harness<'static, Shell>) {
    harness.get_by_label("Research").click();
    harness.run();
    harness.get_by_label("List").click();
    harness.run_steps(1);
    wait_for_rows(harness);
}

/// Wait for the scan the List dialog started to land and be applied.
///
/// The rows are read on the blocking pool, so the dialog opens before they
/// arrive and the window's housekeeping pass fills them in: a test that asserts
/// on a row waits here rather than on a frame count.
fn wait_for_rows(harness: &mut Harness<'static, Shell>) {
    for _ in 0..600 {
        harness.run_steps(1);
        if harness.state().app().research_list_rows().is_some() {
            harness.run();
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("the research list scan did not land within 3s");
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

/// How long a closing dialog is watched for a report, in milliseconds.
///
/// A research command is dispatched onto the runtime
/// (`App::spawn_research_query`), so a report the dialog should not have started
/// arrives a moment after the click that did not start one.
const COMMAND_SETTLE: std::time::Duration = std::time::Duration::from_millis(300);

/// The events a research command publishes when it runs: the report a finished
/// query opens ([`Event::ReportBlock`]), a run's own streamed delta, the viewer
/// a row's **View** opens, and the question a run asks.
///
/// # Arguments
///
/// * `event` - the event read off the App's bus.
fn is_research_command_event(event: &Event) -> bool {
    matches!(
        event,
        Event::ReportBlock { .. }
            | Event::TextDelta { .. }
            | Event::AgentNotice { .. }
            | Event::OpenResearchView { .. }
            | Event::QuestionRequested { .. }
    )
}

/// Assert that a dialog closed by `closed_by` ran no `/research` command.
///
/// What Close and Esc promise is that they run nothing, so this looks for what a
/// research command publishes - a report block or a streamed delta (the verbs
/// `update`, `list`, `search`, `show` all produce one), the viewer **View**
/// opens, a question a run asks - and for a report written into the transcript.
/// The dispatch is asynchronous, so the bus is watched for [`COMMAND_SETTLE`]
/// rather than read once.
///
/// The App's bus is shared with every other subsystem, so asserting it *silent*
/// tests those subsystems instead: a housekeeping pass refreshes the sidebar's
/// project remotes off the UI thread, and that read publishes
/// [`Event::ProjectUpdated`] wherever it lands - inside this window on a loaded
/// machine, which is how the whole-bus assertion this replaces failed on CI.
///
/// # Arguments
///
/// * `bus` - the App's event bus subscription, taken before the dialog opened.
/// * `app` - the App, for the transcript a run would write its report into.
/// * `closed_by` - what closed the dialog (`Close`, `Esc`), for the message.
fn assert_no_research_command_ran(
    bus: &mut tokio::sync::broadcast::Receiver<Event>,
    app: &codemason_app_core::app::App,
    closed_by: &str,
) {
    let deadline = std::time::Instant::now() + COMMAND_SETTLE;
    while std::time::Instant::now() < deadline {
        match bus.try_recv() {
            Ok(event) if is_research_command_event(&event) => {
                panic!("{closed_by} runs nothing, yet a research command published {event:?}")
            }
            Ok(_) => {}
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            // A lag can drop events, so the report could have gone with them:
            // the transcript check below is the other half of this one.
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {}
            Err(tokio::sync::broadcast::error::TryRecvError::Closed) => {
                panic!("the event bus closed while {closed_by} was checked")
            }
        }
    }
    assert!(
        transcript_text(app).is_empty(),
        "{closed_by} runs nothing, so nothing is reported"
    );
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
    // R-20 added Stop, which stops the session's newest research run.
    assert_eq!(research_tab_labels(), ["Create", "List", "Stop"]);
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
            RibbonAction::Menu(MenuAction::ResearchCancel),
        ]
    );
    assert_eq!(tab.groups.len(), 1, "one Research group");
    assert_eq!(tab.groups[0].label, "Research");
}

/// R-36: the dialog opens on the topic (the name is suggested from it), with
/// the other options behind Advanced. (Before R-36 it opened on the name; the
/// plan changed that, so this test replaced the one pinning it.)
#[test]
fn test_research_create_opens_with_topic_then_name_and_advanced() {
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
    assert!(harness.get_by_label(TOPIC_LABEL).is_focused());
    assert!(
        harness.query_all_by_label(NAME_LABEL).next().is_some(),
        "the name is offered"
    );
    assert!(
        harness.query_all_by_label(ADVANCED_LABEL).next().is_some(),
        "the other options are behind Advanced"
    );
}

/// Open the Create dialog's Advanced section.
fn open_advanced(harness: &mut Harness<'static, Shell>) {
    harness.get_by_label(ADVANCED_LABEL).click();
    harness.run();
}

#[test]
fn test_research_create_offers_every_create_option_on_its_group_tab() {
    let scratch = Scratch::new("create-options");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    open_advanced(&mut harness);
    // Every option `/research create` documents is reachable: the first
    // screen or the tab of its group holds its field. The loop covers the option list, so an option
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
    harness.get_by_label(NAME_LABEL).click();
    harness.run();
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
    harness.get_by_label(NAME_LABEL).click();
    harness.run();
    harness.get_by_label(NAME_LABEL).type_text("rust-async");
    harness.run();
    open_advanced(&mut harness);
    // `--iterations` takes an integer, so the command refuses "3x" and the
    // dialog says so before anything is started.
    // The body scrolls under a fixed footer (R-43): bring the field into
    // view first, as a reader scrolls to it.
    harness.get_by_label("Iterations").scroll_to_me();
    harness.run();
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

/// R-43: the Create dialog's footer is fixed under a body that scrolls, so at
/// the smallest window the shell runs in, with every option group's tabs
/// open, Start and Cancel are on screen inside the dialog.
#[test]
fn test_research_create_actions_stay_in_view_at_the_smallest_window() {
    let scratch = Scratch::new("create-smallest");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    harness.set_size(egui::vec2(640.0, 480.0));
    harness.run();
    open_entry(&mut harness, "Create");
    open_advanced(&mut harness);
    let dialog = harness
        .get_by_role_and_label(egui::accesskit::Role::Dialog, RESEARCH_CREATE_TITLE)
        .rect();
    for label in [OK_CREATE, CANCEL_CREATE] {
        let action = harness.get_by_label(label).rect();
        assert!(
            action.bottom() <= dialog.bottom() + 0.5 && action.bottom() <= 480.0,
            "{label} is in view: {action:?} vs {dialog:?}"
        );
    }
}

/// A long refused option value does not grow the footer past the window:
/// the error is bounded, and Start and Cancel stay on screen.
#[test]
fn test_research_create_long_option_error_keeps_the_actions_in_view() {
    let scratch = Scratch::new("create-long-error");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    open_advanced(&mut harness);
    harness.get_by_label("Iterations").scroll_to_me();
    harness.run();
    harness.get_by_label("Iterations").click();
    harness.run();
    harness
        .get_by_label("Iterations")
        .type_text(&"3x ".repeat(2000));
    harness.run();
    // Typed in the default window, then shown in the smallest one.
    harness.set_size(egui::vec2(640.0, 480.0));
    harness.run();
    for label in [OK_CREATE, CANCEL_CREATE] {
        let action = harness.get_by_label(label).rect();
        assert!(action.bottom() <= 480.0, "{label} is in view: {action:?}");
    }
}

#[test]
fn test_research_create_starts_the_run_with_the_typed_values() {
    let scratch = Scratch::new("create-ok");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    // Each field is clicked before it is typed into: typing goes to whichever
    // field holds the keyboard, which is the one last clicked.
    harness.get_by_label(NAME_LABEL).click();
    harness.run();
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
    // An enumerated option is a dropdown: the value is picked out of the menu
    // rather than typed, so a value the command would refuse cannot be entered.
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
        text.contains("[research] Research Progress - `rust-async`"),
        "the run was started, and its card is in the transcript: {text}"
    );
    // Nothing was typed into the prompt: the click is not a command line.
    assert!(app.session.input.is_empty(), "{:?}", app.session.input);
}

#[test]
fn test_research_create_enumerated_options_open_on_the_value_the_run_uses() {
    let scratch = Scratch::new("create-choice");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    harness.get_by_label(NAME_LABEL).type_text("rust-async");
    harness.run();
    // A create needs a topic; the run is refused without one.
    harness.get_by_label(TOPIC_LABEL).click();
    harness.run();
    harness.get_by_label(TOPIC_LABEL).type_text("Rust async");
    harness.run();
    // A closed set of values is a dropdown rather than a field to spell a value
    // into, and each one opens on the value `/research create` uses when the flag
    // is not given, so the field says what the run will do rather than naming
    // nothing. `Choice::default_value_in` is that value, and the app-core tests
    // `test_a_choice_opens_on_the_value_the_run_uses_without_the_flag` and
    // `test_a_format_choice_opens_on_the_value_the_selected_mode_runs` prove it is
    // the fallback the backend applies.
    for (label, expected) in [
        ("Depth", "standard"),
        ("Tier", "full"),
        ("Mode", "tiered"),
        ("Format", "report"),
    ] {
        assert_eq!(
            harness
                .get_by_role_and_label(Role::ComboBox, label)
                .accesskit_node()
                .value(),
            Some(expected.to_string()),
            "{label} opens on the value the run uses when the flag is omitted"
        );
    }
    let tier = harness.get_by_role_and_label(Role::ComboBox, "Tier");
    tier.click();
    harness.run();
    // The menu holds exactly the values the command accepts.
    for option in ["light", "full", "dissertation"] {
        harness.get_by_role_and_label(Role::MenuItem, option);
    }
    harness
        .get_by_role_and_label(Role::MenuItem, "dissertation")
        .click();
    harness.run();
    assert_eq!(
        harness
            .get_by_role_and_label(Role::ComboBox, "Tier")
            .accesskit_node()
            .value(),
        Some("dissertation".to_string()),
        "the menu's pick is the field's value"
    );
    // Picking the value the run already uses takes the pick back, so a choice is
    // never stuck.
    harness
        .get_by_role_and_label(Role::ComboBox, "Tier")
        .click();
    harness.run();
    harness
        .get_by_role_and_label(Role::MenuItem, "full")
        .click();
    harness.run();
    assert_eq!(
        harness
            .get_by_role_and_label(Role::ComboBox, "Tier")
            .accesskit_node()
            .value(),
        Some("full".to_string()),
        "the run's own value leaves the option out again"
    );
    harness.get_by_label("Depth").click();
    harness.run();
    harness
        .get_by_role_and_label(Role::MenuItem, "deep")
        .click();
    harness.run();
    harness.get_by_label(OK_CREATE).click();
    harness.run();
    assert!(!create_open(&harness.ctx));
    let text = transcript_text(harness.state().app());
    assert!(
        !text.contains("--tier"),
        "an option left on the value the run uses is left out of the command: {text}"
    );
    assert!(
        text.contains("--depth deep"),
        "a value the reader picked is written: {text}"
    );
}

#[test]
fn test_research_create_competitive_mode_shows_the_format_the_run_will_produce() {
    let scratch = Scratch::new("create-competitive-format");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    harness.get_by_label(NAME_LABEL).type_text("rust-async");
    harness.run();
    // A create needs a topic; the run is refused without one.
    harness.get_by_label(TOPIC_LABEL).click();
    harness.run();
    harness.get_by_label(TOPIC_LABEL).type_text("Rust async");
    harness.run();
    // A competitive run produces a comparison table unless a format is named, so
    // that is the format the field opens on: the mode's own default, not a fixed
    // `report` the run would not produce.
    harness
        .get_by_role_and_label(Role::ComboBox, "Mode")
        .click();
    harness.run();
    harness
        .get_by_role_and_label(Role::MenuItem, "competitive")
        .click();
    harness.run();
    assert_eq!(
        harness
            .get_by_role_and_label(Role::ComboBox, "Format")
            .accesskit_node()
            .value(),
        Some("comparison-table".to_string()),
        "the format field follows the mode it is under"
    );
    harness.get_by_label(OK_CREATE).click();
    harness.run();
    let text = transcript_text(harness.state().app());
    assert!(
        text.contains("--mode competitive"),
        "the mode the reader picked is written: {text}"
    );
    // Left on the value the mode produces, the format is the flag left out.
    assert!(
        !text.contains("--format"),
        "the format the mode implies is left out of the command: {text}"
    );
}

#[test]
fn test_research_create_competitive_mode_keeps_an_explicit_report() {
    let scratch = Scratch::new("create-competitive-report");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    harness.get_by_label(NAME_LABEL).type_text("rust-async");
    harness.run();
    // A create needs a topic; the run is refused without one.
    harness.get_by_label(TOPIC_LABEL).click();
    harness.run();
    harness.get_by_label(TOPIC_LABEL).type_text("Rust async");
    harness.run();
    harness
        .get_by_role_and_label(Role::ComboBox, "Mode")
        .click();
    harness.run();
    harness
        .get_by_role_and_label(Role::MenuItem, "competitive")
        .click();
    harness.run();
    // Under competitive mode `report` is a format to ask for, not the flag left
    // out: omitting `--format` there means the comparison table, so a pick of
    // `report` has to be written or the reader cannot get the report they chose.
    harness
        .get_by_role_and_label(Role::ComboBox, "Format")
        .click();
    harness.run();
    harness
        .get_by_role_and_label(Role::MenuItem, "report")
        .click();
    harness.run();
    assert_eq!(
        harness
            .get_by_role_and_label(Role::ComboBox, "Format")
            .accesskit_node()
            .value(),
        Some("report".to_string()),
        "the field shows the format the reader picked"
    );
    harness.get_by_label(OK_CREATE).click();
    harness.run();
    let text = transcript_text(harness.state().app());
    assert!(
        text.contains("--format report"),
        "an explicit report survives the mode's implied format: {text}"
    );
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
    open_list(&mut harness);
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
    // Each row carries View and its menu (R-32/R-33), named for the item
    // they act on so a screen reader hears which row a button belongs to.
    assert!(
        harness
            .query_all_by_label(&format!("{MORE_LABEL} topic-a"))
            .next()
            .is_some(),
        "the row has a menu"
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
    open_list(&mut harness);
    let dialog = harness
        .get_by_role_and_label(egui::accesskit::Role::Dialog, RESEARCH_LIST_TITLE)
        .rect();
    // View is first and the row's menu beside it (R-33).
    let update_a = harness.get_by_label("View topic-a").rect();
    let view_a = harness
        .get_by_label(&format!("{MORE_LABEL} topic-a"))
        .rect();
    let update_b = harness.get_by_label("View topic-b").rect();
    // The two rows' columns line up: the same button in each row starts at the
    // same x.
    assert!(
        (update_a.left() - update_b.left()).abs() < 0.5,
        "the rows' action columns line up: {} vs {}",
        update_a.left(),
        update_b.left()
    );
    // View sits left of the menu, both at the row's right edge and inside the
    // dialog, so neither is pushed out by a long title.
    assert!(
        update_a.right() < view_a.left(),
        "View sits left of the menu: {} vs {}",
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
    open_list(&mut harness);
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
    open_list(&mut harness);
    harness.get_by_label(CLOSE_LIST).click();
    harness.run();
    assert!(!list_open(&harness.ctx), "Close closes the dialog");
    assert_no_research_command_ran(&mut bus, harness.state().app(), "Close");
}

#[test]
fn test_research_list_esc_closes_running_nothing() {
    let scratch = Scratch::new("list-esc");
    scratch.item("topic-a", "Topic A");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    let mut bus = harness.state().app().event_bus.subscribe();
    open_list(&mut harness);
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(!list_open(&harness.ctx), "Esc closes the table");
    assert_no_research_command_ran(&mut bus, harness.state().app(), "Esc");
}

#[test]
fn test_research_list_update_runs_the_update_command() {
    let scratch = Scratch::new("list-update");
    scratch.item("topic-a", "Topic A");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    let mut bus = harness.state().app().event_bus.subscribe();
    open_list(&mut harness);
    // Update is in the row's menu, behind a confirmation (R-33).
    harness
        .get_by_label(&format!("{MORE_LABEL} topic-a"))
        .click();
    harness.run();
    harness.get_by_label(UPDATE_LABEL).click();
    harness.run();
    assert!(list_open(&harness.ctx), "Update asks before it runs");
    assert!(
        harness
            .query_all_by_label_contains("recorded no command to replay")
            .next()
            .is_some(),
        "the confirmation says what the update would replay"
    );
    harness.get_by_label(CONFIRM_LABEL).click();
    harness.run();
    assert!(
        !list_open(&harness.ctx),
        "the dialog closes so the run's report is not behind a table"
    );
    // The row ran `/research update <name>`: the fixture records no invocation
    // to replay, so the command refuses it by name - which is exactly the
    // report a typed `/research update topic-a` gives.
    // The refusal is reported in the run's card, as the failure that ends it.
    let event = wait_for(
        &mut bus,
        |event| matches!(event, Event::AgentNotice { message, .. } if message.contains("topic-a failed:")),
    );
    let Event::AgentNotice { message, .. } = event else {
        unreachable!("the waiter matched an agent notice, not {event:?}");
    };
    assert!(message.contains("no invocation recorded"), "{message}");
}

/// R-55: Continue is in the row's menu, asks first, and runs `/research
/// continue <name> <follow-up>` with the follow-up typed into its field.
#[test]
fn test_research_list_continue_runs_the_continue_command_with_its_follow_up() {
    let scratch = Scratch::new("list-continue");
    scratch.item("topic-a", "Topic A");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    harness
        .get_by_label(&format!("{MORE_LABEL} topic-a"))
        .click();
    harness.run();
    harness.get_by_label(CONTINUE_LABEL).click();
    harness.run();
    assert!(list_open(&harness.ctx), "Continue asks before it runs");
    harness.get_by_label(FOLLOW_UP_LABEL).click();
    harness.run();
    harness
        .get_by_label(FOLLOW_UP_LABEL)
        .type_text("does it scale?");
    harness.run();
    harness.get_by_label(CONFIRM_LABEL).click();
    harness.run();
    assert!(
        !list_open(&harness.ctx),
        "the dialog closes for the run's card"
    );
    let card = harness
        .state()
        .app()
        .research_progress
        .iter()
        .find(|card| card.name == "topic-a")
        .cloned()
        .expect("the continue run has a card");
    assert_eq!(
        card.invocation.as_deref(),
        Some("/research continue topic-a does it scale?"),
    );
}

#[test]
fn test_research_list_view_opens_the_items_report_in_the_viewer() {
    let scratch = Scratch::new("list-view");
    scratch.item("topic-a", "Topic A");
    let (runtime, mut harness) = rig(scratch.dir.dir());
    let mut bus = harness.state().app().event_bus.subscribe();
    open_list(&mut harness);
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

#[test]
fn test_research_list_says_it_is_waiting_while_the_rows_are_read() {
    /// The dialog on its own: the App, and whether it has been opened yet.
    struct Probe {
        /// The App whose research items are read.
        app: codemason_app_core::app::App,
        /// Whether the dialog has been opened, so it is opened once.
        opened: bool,
    }
    // Nothing applies the scan in this harness - that is the window's
    // housekeeping pass - so the dialog stays in the state it opens in: what it
    // says while the rows are being read. Opening a large collection must not
    // hold a frame up, which is why it says that rather than drawing an empty
    // table.
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let _enter = runtime.enter();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(900.0, 700.0))
        .build_ui_state(
            |ui, probe: &mut Probe| {
                if !probe.opened {
                    probe.opened = true;
                    list_dialog::open(ui.ctx(), &mut probe.app);
                }
                if list_dialog::show(ui.ctx(), &probe.app).is_some() {
                    unreachable!("no row is drawn while the list is unread");
                }
            },
            Probe {
                app: support::make_app(),
                opened: false,
            },
        );
    // A dialog's first frame lays it out with no size yet; it is drawn from the
    // second frame on.
    harness.run_steps(2);
    assert!(
        harness.state().app.research_list_rows().is_none(),
        "the rows are read off the UI thread, so they are not there yet"
    );
    assert!(
        harness.query_all_by_label(READING).next().is_some(),
        "the dialog says it is reading"
    );
    assert!(
        harness.query_all_by_label(NOTHING_TO_SHOW).next().is_none(),
        "an unread list is not an empty one"
    );
}

/// R-43: the columns share the dialog's width, so at the smallest window the
/// shell runs in every row's actions are inside the dialog without scrolling.
#[test]
fn test_research_list_actions_fit_the_smallest_window() {
    let scratch = Scratch::new("list-smallest");
    scratch.item(
        "topic-a",
        "A title long enough to need the whole title column",
    );
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    // The smallest window the shell runs in.
    harness.set_size(egui::vec2(640.0, 480.0));
    harness.run();
    open_list(&mut harness);
    let dialog = harness
        .get_by_role_and_label(egui::accesskit::Role::Dialog, RESEARCH_LIST_TITLE)
        .rect();
    let menu = harness
        .get_by_label(&format!("{MORE_LABEL} topic-a"))
        .rect();
    let view = harness
        .get_by_label(&format!("{VIEW_LABEL} topic-a"))
        .rect();
    assert!(
        menu.right() <= dialog.right() + 0.5 && menu.bottom() <= dialog.bottom() + 0.5,
        "the row's menu is inside the dialog: {menu:?} vs {dialog:?}"
    );
    assert!(
        view.left() >= dialog.left(),
        "View is inside the dialog: {view:?} vs {dialog:?}"
    );
}

/// A window too narrow for every column's floor - here a large zoom - leaves
/// the table wider than the dialog, and it scrolls sideways to the actions.
#[test]
fn test_research_list_scrolls_sideways_to_its_actions_in_a_narrow_window() {
    let scratch = Scratch::new("list-narrow");
    scratch.item("topic-a", "Topic A");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    // The smallest window the shell runs in at 150% zoom: 640 pixels are
    // about 427 points, too narrow for the columns' floors.
    harness.set_size(egui::vec2(427.0, 480.0));
    harness.run();
    open_list(&mut harness);
    let dialog = harness
        .get_by_role_and_label(egui::accesskit::Role::Dialog, RESEARCH_LIST_TITLE)
        .rect();
    // The row's last action is its menu button (R-32).
    let view = format!("{MORE_LABEL} topic-a");
    let before = harness.get_by_label(&view).rect();
    assert!(
        before.right() > dialog.right(),
        "the columns are wider than a narrow dialog: {} vs {}",
        before.right(),
        dialog.right()
    );
    // The table scrolls sideways - the heading row and the item rows together -
    // so the actions can be brought into view instead of being cut off past the
    // dialog's edge.
    // Over the table's row: the dialog's centre can fall on the Show archived
    // chip above the table, which does not scroll.
    let row = harness.get_by_label("topic-a").rect();
    harness.hover_at(row.center());
    harness.run_steps(3);
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Page,
        delta: egui::vec2(-1.0, 0.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run_steps(30);
    let after = harness.get_by_label(&view).rect();
    assert!(
        after.left() < before.left() - 1.0,
        "the table scrolled sideways: {} vs {}",
        after.left(),
        before.left()
    );
    assert!(
        after.right() <= dialog.right() + 0.5,
        "the actions come inside the dialog: {} vs {}",
        after.right(),
        dialog.right()
    );
}

#[test]
fn test_research_view_keys_page_the_report_and_keep_one_position() {
    let scratch = Scratch::new("view-keys");
    let (runtime, mut harness) = rig(scratch.dir.dir());
    // A report far taller than the viewer, so it has somewhere to scroll: the
    // document itself is the fixture, since a viewer only needs its markdown.
    let markdown: String = (1..=200)
        .map(|n| format!("Paragraph {n} of the report.\n\n"))
        .collect();
    runtime.block_on(
        harness
            .state_mut()
            .app_mut()
            .handle_event(Event::OpenResearchView {
                name: "topic-a".to_string(),
                path: scratch.dir.dir().join("RESEARCH.md"),
                markdown,
            }),
    );
    harness.run();
    let room = {
        let view = harness
            .state()
            .app()
            .research_view
            .as_ref()
            .expect("the report is open");
        assert!(
            view.max_scroll > 10,
            "the body's room is what app-core's keys page inside: {}",
            view.max_scroll
        );
        assert_eq!(
            view.scroll_offset, view.max_scroll,
            "it opens on the report's first line"
        );
        view.max_scroll
    };
    // The first paragraph, whose place is where the body is drawn: the key has
    // to move the drawing, not only the number app-core keeps.
    let first = "Paragraph 1 of the report";
    let before = harness
        .query_all_by_label_contains(first)
        .next()
        .expect("the report's first paragraph is drawn")
        .rect();
    // PgDn moves toward the end of the report: app-core's offset counts from the
    // bottom, and the drawn body follows it, so the key and the body are one
    // position rather than two.
    harness.key_press(egui::Key::PageDown);
    harness.run();
    let after = harness
        .query_all_by_label_contains(first)
        .next()
        .expect("the first paragraph is still drawn")
        .rect();
    assert!(
        after.top() < before.top() - 1.0,
        "the body followed the key: {} vs {}",
        after.top(),
        before.top()
    );
    let paged = harness
        .state()
        .app()
        .research_view
        .as_ref()
        .expect("still open")
        .scroll_offset;
    assert!(paged < room, "PgDn moved on: {paged} of {room}");
    // And PgUp comes back, from wherever the page left it.
    harness.key_press(egui::Key::PageUp);
    harness.run();
    let back = harness
        .state()
        .app()
        .research_view
        .as_ref()
        .expect("still open")
        .scroll_offset;
    assert!(back > paged, "PgUp came back: {back} vs {paged}");
}

/// R-25: the viewer prepares its report once, not on every frame, and lays
/// out only the sections near the view.
#[test]
fn test_research_view_prepares_the_report_once() {
    let scratch = Scratch::new("view-once");
    let (runtime, mut harness) = rig(scratch.dir.dir());
    let markdown: String = (1..=60)
        .map(|n| format!("## Section {n}\n\nSee https://example.com/{n} for more.\n\n"))
        .collect();
    runtime.block_on(
        harness
            .state_mut()
            .app_mut()
            .handle_event(Event::OpenResearchView {
                name: "topic-a".to_string(),
                path: scratch.dir.dir().join("RESEARCH.md"),
                markdown,
            }),
    );
    let before = codemason_gui::panels::messages::document_preparations();
    for _ in 0..10 {
        harness.run();
    }
    assert_eq!(
        codemason_gui::panels::messages::document_preparations() - before,
        1,
        "ten frames prepare the report once"
    );
    // The outline beside the body (R-40) lists every heading as an option;
    // these count the body's own text only.
    let in_body = |label: &str| {
        harness
            .query_all_by_label(label)
            .filter(|node| node.accesskit_node().role() != Role::ListBoxOption)
            .count()
    };
    assert_eq!(in_body("Section 1"), 1, "the first section is drawn");
    assert_eq!(
        in_body("Section 60"),
        0,
        "a section far below the view is not laid out"
    );
}

/// R-27: a long List draws only the rows in view.
#[test]
fn test_research_list_draws_only_visible_rows() {
    let scratch = Scratch::new("list-many");
    for n in 0..120 {
        scratch.item(&format!("topic-{n:03}"), &format!("Topic {n:03}"));
    }
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    assert_eq!(
        harness.state().app().research_list_rows().map(<[_]>::len),
        Some(120)
    );
    let drawn = harness
        .query_all_by_label_contains(&format!("{VIEW_LABEL} topic-"))
        .count();
    assert!(drawn > 0, "the first rows are drawn");
    assert!(drawn < 40, "only the rows in view are drawn: {drawn}");
}

/// R-31: a card button runs its `/research` command through the same path a
/// typed command takes, and refuses a line that is not one.
#[test]
fn test_research_card_runs_its_recorded_research_command() {
    let scratch = Scratch::new("card-run");
    scratch.item("topic-a", "Topic A");
    let (runtime, mut harness) = rig(scratch.dir.dir());
    let mut bus = harness.state().app().event_bus.subscribe();
    {
        let _enter = runtime.enter();
        harness.state_mut().app_mut().research_run_from_card(
            "topic-a",
            "Topic A",
            "/research open topic-a",
        );
    }
    let event = wait_for(&mut bus, |event| {
        matches!(event, Event::OpenResearchView { .. })
    });
    let Event::OpenResearchView { name, .. } = event else {
        unreachable!("the waiter matched an open-research-view event");
    };
    assert_eq!(name, "topic-a");

    let app = harness.state_mut().app_mut();
    app.research_run_from_card("topic-a", "Topic A", "rm -rf /");
    assert!(
        app.status.contains("no /research command"),
        "a line that is not a /research command is refused: {}",
        app.status
    );
}

/// Write an item whose frontmatter records `status` and `invocation`.
fn item_with(scratch: &Scratch, name: &str, status: &str, invocation: Option<&str>) {
    let dir = scratch.dir.dir().join("research").join(name);
    std::fs::create_dir_all(&dir).expect("research item dir");
    let invocation = invocation
        .map(|line| format!("invocation: \"{line}\"\n"))
        .unwrap_or_default();
    std::fs::write(
        dir.join("RESEARCH-2025-02-14.md"),
        format!(
            "---\nname: {name}\ntitle: {name}\ntopic: {name}\nstatus: {status}\n\
             created: 2025-02-14T09:00:00Z\nmodified: 2025-02-14T09:00:00Z\n{invocation}---\n\n\
             # {name}\n"
        ),
    )
    .expect("report");
}

/// R-32: archived items are hidden until Show archived is on, and then their
/// menu offers Unarchive instead of Archive.
#[test]
fn test_research_list_shows_archived_items_behind_the_chip() {
    let scratch = Scratch::new("list-archived");
    scratch.item("kept", "Kept");
    item_with(&scratch, "old", "archived", None);
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    assert!(harness.query_all_by_label("old").next().is_none());
    harness.get_by_label(SHOW_ARCHIVED_LABEL).click();
    harness.run();
    assert!(
        harness.query_all_by_label("old").next().is_some(),
        "the chip shows the archived item"
    );
    harness.get_by_label(&format!("{MORE_LABEL} old")).click();
    harness.run();
    harness.get_by_label(UNARCHIVE_LABEL);
    assert!(harness.query_by_label(ARCHIVE_LABEL).is_none());
}

/// R-33: Update's confirmation shows the command it will replay.
#[test]
fn test_research_list_update_confirmation_shows_the_recorded_command() {
    let scratch = Scratch::new("list-update-confirm");
    item_with(
        &scratch,
        "topic-a",
        "complete",
        Some("/research create topic-a rust async"),
    );
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    harness
        .get_by_label(&format!("{MORE_LABEL} topic-a"))
        .click();
    harness.run();
    harness.get_by_label(UPDATE_LABEL).click();
    harness.run();
    assert!(
        harness
            .query_all_by_label_contains("/research create topic-a rust async")
            .next()
            .is_some(),
        "the confirmation names the recorded command"
    );
}

/// A long recorded command scrolls inside the confirmation, so Back and
/// Confirm stay on screen.
#[test]
fn test_research_list_long_confirmation_keeps_its_buttons_in_view() {
    let scratch = Scratch::new("list-long-confirm");
    let long = format!("/research create topic-a {}", "rust async ".repeat(400));
    item_with(&scratch, "topic-a", "complete", Some(&long));
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    harness.set_size(egui::vec2(640.0, 480.0));
    harness.run();
    open_list(&mut harness);
    harness
        .get_by_label(&format!("{MORE_LABEL} topic-a"))
        .click();
    harness.run();
    harness.get_by_label(UPDATE_LABEL).click();
    harness.run();
    for label in [list_dialog::BACK_LABEL, CONFIRM_LABEL] {
        let button = harness.get_by_label(label).rect();
        assert!(button.bottom() <= 480.0, "{label} is in view: {button:?}");
    }
}

/// The List's rows shrink to the room a short window leaves, so the dialog
/// stays inside the window.
#[test]
fn test_research_list_fits_a_short_window() {
    let scratch = Scratch::new("list-short");
    scratch.item("topic-a", "A");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    harness.set_size(egui::vec2(427.0, 200.0));
    harness.run();
    open_list(&mut harness);
    let dialog = harness
        .get_by_role_and_label(egui::accesskit::Role::Dialog, RESEARCH_LIST_TITLE)
        .rect();
    assert!(dialog.bottom() <= 200.0, "{dialog:?}");
}

/// R-32: Delete asks first, then deletes the item as `/research delete --yes`.
#[test]
fn test_research_list_delete_asks_then_deletes() {
    let scratch = Scratch::new("list-delete");
    scratch.item("topic-a", "Topic A");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    let mut bus = harness.state().app().event_bus.subscribe();
    open_list(&mut harness);
    harness
        .get_by_label(&format!("{MORE_LABEL} topic-a"))
        .click();
    harness.run();
    harness.get_by_label(DELETE_LABEL).click();
    harness.run();
    let item = scratch.dir.dir().join("research").join("topic-a");
    assert!(item.exists(), "nothing is deleted before the confirmation");
    harness.get_by_label(CONFIRM_LABEL).click();
    harness.run();
    wait_for(
        &mut bus,
        |event| matches!(event, Event::ReportBlock { text, .. } if text.contains("Deleted research/topic-a")),
    );
    assert!(!item.exists(), "the item's folder is gone");
}

/// R-35: the search field narrows the rows, a heading sorts by its column, and
/// the topic is shown under the title.
#[test]
fn test_research_list_searches_sorts_and_shows_the_topic() {
    let scratch = Scratch::new("list-search");
    scratch.item("zeta", "Zeta");
    scratch.item("alpha", "Alpha");
    let topical = scratch.dir.dir().join("research").join("topical");
    std::fs::create_dir_all(&topical).expect("item dir");
    std::fs::write(
        topical.join("RESEARCH-2025-02-14.md"),
        "---\nname: topical\ntitle: Short title\ntopic: how async runtimes schedule work\n\
         status: complete\ncreated: 2025-02-14T09:00:00Z\nmodified: 2025-02-14T09:00:00Z\n---\n",
    )
    .expect("report");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    assert!(
        harness
            .query_all_by_label("how async runtimes schedule work")
            .next()
            .is_some(),
        "the topic is shown under the title"
    );
    // Name order, A to Z, by the Name heading.
    harness
        .get_by_label(&format!("{SORT_BY_LABEL} Name"))
        .click();
    harness.run();
    let alpha = harness.get_by_label("alpha").rect();
    let zeta = harness.get_by_label("zeta").rect();
    assert!(alpha.top() < zeta.top(), "alpha sorts above zeta");
    harness
        .get_by_label(&format!("{SORT_BY_LABEL} Name"))
        .click();
    harness.run();
    let alpha = harness.get_by_label("alpha").rect();
    let zeta = harness.get_by_label("zeta").rect();
    assert!(alpha.top() > zeta.top(), "a second click reverses it");

    harness.get_by_label(SEARCH_LABEL).click();
    harness.run();
    harness.get_by_label(SEARCH_LABEL).type_text("zet");
    harness.run();
    assert!(harness.query_all_by_label("alpha").next().is_none());
    assert!(harness.query_all_by_label("zeta").next().is_some());
}

/// Open the viewer on a 60-section report in item `name`, whose frontmatter
/// records 7 sources and the command that made it.
fn open_long_report(
    scratch: &Scratch,
    runtime: &tokio::runtime::Runtime,
    harness: &mut Harness<'static, Shell>,
    name: &str,
) {
    let dir = scratch.dir.dir().join("research").join(name);
    std::fs::create_dir_all(&dir).expect("item dir");
    let body: String = (1..=60)
        .map(|n| {
            // Tall sections, so the body shows only the first few.
            format!(
                "## Section {n}\n\nText of part {n}.\n\n{}",
                "A filler line.\n\n".repeat(8)
            )
        })
        .collect();
    let path = dir.join("RESEARCH-2025-02-14.md");
    std::fs::write(
        &path,
        format!(
            "---\nname: {name}\ntitle: {name}\ntopic: {name}\nstatus: complete\n\
             created: 2025-02-14T09:00:00Z\nmodified: 2025-02-14T09:00:00Z\nsources: 7\n\
             invocation: \"/research {name} a topic\"\n---\n\n{body}"
        ),
    )
    .expect("report");
    runtime.block_on(
        harness
            .state_mut()
            .app_mut()
            .handle_event(Event::OpenResearchView {
                name: name.to_string(),
                path,
                markdown: body,
            }),
    );
    harness.run_steps(3);
}

/// Whether the body (not the outline) shows `label`.
fn body_shows(harness: &Harness<'static, Shell>, label: &str) -> bool {
    harness
        .query_all_by_label(label)
        .any(|node| node.accesskit_node().role() != Role::ListBoxOption)
}

/// R-40: the viewer states the item's metadata, and Update says what it will
/// run before it runs.
#[test]
fn test_research_view_shows_metadata_and_confirms_update() {
    use codemason_gui::dialogs::research_view::{BACK_LABEL, CONFIRM_UPDATE_LABEL, UPDATE_LABEL};
    let scratch = Scratch::new("view-meta");
    let (runtime, mut harness) = rig(scratch.dir.dir());
    open_long_report(&scratch, &runtime, &mut harness, "meta-run");
    harness.get_by_label("complete - 7 sources - updated 2025-02-14 09:00 UTC");
    harness.get_by_label("Open folder");
    harness.get_by_label("Copy path");
    harness.get_by_label("Build deck");
    harness.get_by_label(UPDATE_LABEL).click();
    harness.run();
    harness.get_by_label("Update runs again: /research meta-run a topic");
    harness.get_by_label(CONFIRM_UPDATE_LABEL);
    harness.get_by_label(BACK_LABEL).click();
    harness.run();
    assert!(
        harness.query_by_label(CONFIRM_UPDATE_LABEL).is_none(),
        "Back leaves without running"
    );
    assert!(harness.state().app().research_view.is_some());
}

/// R-40: a heading in the outline scrolls the body to it, and Ctrl+F finds
/// text and goes to its section.
#[test]
fn test_research_view_outline_and_find_scroll_the_body() {
    use codemason_gui::dialogs::research_view::FIND_LABEL;
    let scratch = Scratch::new("view-outline");
    let (runtime, mut harness) = rig(scratch.dir.dir());
    open_long_report(&scratch, &runtime, &mut harness, "outline-run");
    // Section 12 is in the outline's view but below the body's.
    assert!(!body_shows(&harness, "Section 12"), "starts at the top");
    harness
        .get_by_role_and_label(Role::ListBoxOption, "Section 12")
        .click();
    harness.run_steps(3);
    assert!(
        body_shows(&harness, "Section 12"),
        "the outline scrolled to it"
    );
    assert!(!body_shows(&harness, "Section 1"), "the top left the view");
    harness.key_press_modifiers(
        egui::Modifiers::CTRL | egui::Modifiers::COMMAND,
        egui::Key::F,
    );
    harness.run_steps(2);
    assert!(
        harness.get_by_label(FIND_LABEL).is_focused(),
        "Ctrl+F focuses find"
    );
    harness.get_by_label(FIND_LABEL).type_text("part 45.");
    harness.run_steps(3);
    harness.get_by_label("1 of 1 sections");
    assert!(
        body_shows(&harness, "Section 45"),
        "find scrolled to the match"
    );
}

/// PR #242 review: Enter in the find field goes to the next match and leaves
/// the field focused, so a reader can keep pressing it.
#[test]
fn test_research_view_enter_in_find_goes_to_the_next_match() {
    use codemason_gui::dialogs::research_view::FIND_LABEL;
    let scratch = Scratch::new("view-find-enter");
    let (runtime, mut harness) = rig(scratch.dir.dir());
    open_long_report(&scratch, &runtime, &mut harness, "find-enter-run");
    harness.key_press_modifiers(
        egui::Modifiers::CTRL | egui::Modifiers::COMMAND,
        egui::Key::F,
    );
    harness.run_steps(2);
    // "part 2" is in sections 2 and 20 to 29.
    harness.get_by_label(FIND_LABEL).type_text("part 2");
    harness.run_steps(3);
    harness.get_by_label("1 of 11 sections");
    harness.key_press(egui::Key::Enter);
    harness.run_steps(3);
    harness.get_by_label("2 of 11 sections");
    assert!(
        harness.get_by_label(FIND_LABEL).is_focused(),
        "the field keeps the keyboard"
    );
}

/// PR #242 review: the viewer's actions take the keyboard focus, and Enter on
/// the focused one presses it.
#[test]
fn test_research_view_actions_are_reachable_from_the_keyboard() {
    use codemason_gui::dialogs::research_view::{CONFIRM_UPDATE_LABEL, UPDATE_LABEL};
    let scratch = Scratch::new("view-keyboard");
    let (runtime, mut harness) = rig(scratch.dir.dir());
    open_long_report(&scratch, &runtime, &mut harness, "keyboard-run");
    harness.get_by_label(UPDATE_LABEL).focus();
    harness.run();
    assert!(
        harness.get_by_label(UPDATE_LABEL).is_focused(),
        "Update is in the Tab ring"
    );
    harness.key_press(egui::Key::Enter);
    harness.run_steps(2);
    harness.get_by_label(CONFIRM_UPDATE_LABEL);
}

/// R-55: the GUI column of the lifecycle parity table. Every action the table
/// lists is in the List's row menu - Unarchive on an archived row, the rest
/// on an active one - except Cancel, which is the running card's Stop button
/// (`test_research_widget_stop_button_reports_a_click_while_running`).
#[test]
fn test_research_list_offers_every_lifecycle_action() {
    let scratch = Scratch::new("list-parity");
    scratch.item("kept", "Kept");
    item_with(&scratch, "old", "archived", None);
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    harness.get_by_label(SHOW_ARCHIVED_LABEL).click();
    harness.run();
    let mut offered = std::collections::BTreeSet::new();
    for row in ["kept", "old"] {
        harness.get_by_label(&format!("{MORE_LABEL} {row}")).click();
        harness.run();
        for action in codemason_research::cli::LIFECYCLE_ACTIONS {
            if harness.query_by_label(action.action).is_some() {
                offered.insert(action.action);
            }
        }
        harness.key_press(egui::Key::Escape);
        harness.run();
        if !list_open(&harness.ctx) {
            open_list(&mut harness);
            harness.get_by_label(SHOW_ARCHIVED_LABEL).click();
            harness.run();
        }
    }
    let missing: Vec<&str> = codemason_research::cli::LIFECYCLE_ACTIONS
        .iter()
        .map(|action| action.action)
        .filter(|action| *action != "Cancel" && !offered.contains(action))
        .collect();
    assert!(missing.is_empty(), "the List offers no {missing:?}");
}

/// R-56: over 100 frames a 200 KB report is parsed once, and a List of 120
/// items lays out the same few rows each frame: neither count grows with
/// the frames drawn or, for the List, with the number of items.
#[test]
fn test_research_repaint_work_stays_flat_over_100_frames() {
    let scratch = Scratch::new("repaint-flat");
    for n in 0..120 {
        scratch.item(&format!("topic-{n:03}"), &format!("Topic {n:03}"));
    }
    let (runtime, mut harness) = rig(scratch.dir.dir());

    let mut markdown = String::new();
    let mut n = 0;
    while markdown.len() < 200 * 1024 {
        n += 1;
        markdown.push_str(&format!(
            "## Section {n}\n\nSee https://example.com/{n} for more on this point.\n\n"
        ));
    }
    runtime.block_on(
        harness
            .state_mut()
            .app_mut()
            .handle_event(Event::OpenResearchView {
                name: "topic-000".to_string(),
                path: scratch.dir.dir().join("RESEARCH.md"),
                markdown,
            }),
    );
    let parses = codemason_gui::panels::messages::document_preparations;
    let before = parses();
    for _ in 0..100 {
        harness.run();
    }
    assert_eq!(parses() - before, 1, "100 frames parse the report once");
    harness.key_press(egui::Key::Escape);
    harness.run();

    open_list(&mut harness);
    let rows = codemason_gui::material::table::rows_laid_out;
    // `step` draws exactly one frame. `run` keeps stepping while a repaint is
    // due now, and the window's wall-clock housekeeping deadline can fall due
    // mid-loop on a slow runner, so counting `run` calls as frames is flaky.
    let first = rows();
    harness.step();
    let per_frame = rows() - first;
    assert!(
        per_frame > 0 && per_frame < 40,
        "one frame lays out only the rows in view: {per_frame}"
    );
    let start = rows();
    for _ in 0..100 {
        harness.step();
    }
    assert_eq!(
        rows() - start,
        100 * per_frame,
        "every frame lays out the same rows"
    );
}

/// Wait until `path` has been written: an export runs on the runtime, so the
/// file lands a moment after the click that asked for it.
///
/// `tokio::fs::write` creates the file before it writes the bytes, so a bare
/// `exists()` can return on a file that is still empty (or partially written)
/// and the caller then reads the wrong content. Wait for a non-zero length
/// that holds across two polls instead.
fn wait_for_file(harness: &mut Harness<'static, Shell>, path: &std::path::Path) {
    let mut last_len = None;
    for _ in 0..600 {
        harness.run_steps(1);
        let len = std::fs::metadata(path)
            .map(|meta| meta.len())
            .ok()
            .filter(|&len| len > 0);
        if len.is_some() && len == last_len {
            return;
        }
        last_len = len;
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("{} was not written within 6s", path.display());
}

/// Gap G2: the List row menu offers every export format, and an entry writes
/// the report in that format under the item's `export/` folder.
#[test]
fn test_research_list_row_menu_exports_the_report() {
    use codemason_gui::dialogs::research_list::EXPORT_AS_LABEL;
    let scratch = Scratch::new("list-export");
    scratch.item("topic-a", "Topic A");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    harness
        .get_by_label(&format!("{MORE_LABEL} topic-a"))
        .click();
    harness.run();
    for label in ["PDF", "Word (DOCX)", "HTML page", "BibTeX", "RIS"] {
        harness.get_by_label(&format!("{EXPORT_AS_LABEL} {label}"));
    }
    harness
        .get_by_label(&format!("{EXPORT_AS_LABEL} HTML page"))
        .click();
    let out = scratch
        .dir
        .dir()
        .join("research/topic-a/export/RESEARCH-2025-02-14.html");
    wait_for_file(&mut harness, &out);
    let html = std::fs::read_to_string(&out).expect("export readable");
    assert!(html.contains("A fixture report."), "{html}");
}

/// Gap G2: the viewer's Export button opens the format menu, and a format
/// writes the export while the viewer stays open.
#[test]
fn test_research_view_export_menu_writes_the_file() {
    use codemason_gui::dialogs::research_view::EXPORT_LABEL;
    let scratch = Scratch::new("view-export");
    let (runtime, mut harness) = rig(scratch.dir.dir());
    open_long_report(&scratch, &runtime, &mut harness, "export-run");
    harness.get_by_label(EXPORT_LABEL).click();
    harness.run();
    harness.get_by_label("Word (DOCX)").click();
    let out = scratch
        .dir
        .dir()
        .join("research/export-run/export/RESEARCH-2025-02-14.docx");
    wait_for_file(&mut harness, &out);
    assert!(
        harness.state().app().research_view.is_some(),
        "viewer stays open"
    );
}

/// Gap G3: the List row menu's Schedule entry opens the schedule form, and
/// its cadence and notify choice become a research cron event; the row then
/// offers Remove schedule.
#[test]
fn test_research_list_schedule_form_creates_a_schedule() {
    use codemason_gui::dialogs::research_list::{
        NOTIFY_CHANGES_LABEL, SCHEDULE_LABEL, UNSCHEDULE_LABEL,
    };
    let scratch = Scratch::new("list-schedule");
    scratch.item("topic-a", "Topic A");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    harness
        .get_by_label(&format!("{MORE_LABEL} topic-a"))
        .click();
    harness.run();
    harness.get_by_label(SCHEDULE_LABEL).click();
    harness.run();
    harness.get_by_label("Weekly").click();
    harness.run();
    harness.get_by_label(NOTIFY_CHANGES_LABEL).click();
    harness.run();
    harness.get_by_label(CONFIRM_LABEL).click();
    harness.run();
    let row = harness
        .state()
        .app()
        .storage
        .get_cron_event("research-topic-a")
        .expect("read")
        .expect("the form stored a schedule");
    assert_eq!(row.schedule_raw, "every 7d");
    assert_eq!(row.prompt, "/research update topic-a --notify-always");
    open_list(&mut harness);
    harness
        .get_by_label(&format!("{MORE_LABEL} topic-a"))
        .click();
    harness.run();
    harness.get_by_label(UNSCHEDULE_LABEL).click();
    harness.run();
    assert!(
        harness.state().app().research_schedules().is_empty(),
        "Remove schedule deletes the event"
    );
}

/// The schedule form warns while the chosen schedule leaves days that a
/// tracker's time span does not reach, and can be confirmed all the same.
#[test]
fn test_research_schedule_form_warns_about_unsearched_days() {
    use codemason_gui::dialogs::research_list::SCHEDULE_LABEL;
    const WARNING: &str = "`--age 7d` is shorter than the 30 days between runs";
    let scratch = Scratch::new("list-schedule-span");
    let line = "/research create topic-a releases --type track --age 7d";
    item_with(&scratch, "topic-a", "complete", Some(line));
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    harness
        .get_by_label(&format!("{MORE_LABEL} topic-a"))
        .click();
    harness.run();
    harness.get_by_label(SCHEDULE_LABEL).click();
    harness.run();
    harness.get_by_label_contains("written to UPDATE-<edition>.md");
    assert!(harness.query_by_label_contains(WARNING).is_none());
    harness.get_by_label("Monthly").click();
    harness.run();
    harness.get_by_label_contains(WARNING);
    harness.get_by_label("Weekly").click();
    harness.run();
    assert!(harness.query_by_label_contains(WARNING).is_none());
    harness.get_by_label("Monthly").click();
    harness.run();
    harness.get_by_label(CONFIRM_LABEL).click();
    harness.run();
    let row = &harness.state().app().storage;
    let row = row.get_cron_event("research-topic-a").expect("read");
    assert_eq!(row.expect("stored").schedule_raw, "every 30d");
}

/// Gap G3: a scheduled update's change alert is a snackbar whose View changes
/// action opens the change summary and dismisses the alert.
#[test]
fn test_research_alert_snackbar_opens_the_changes() {
    use codemason_app_core::app::research_schedule::ResearchAlert;
    use codemason_gui::dialogs::research_alert::VIEW_CHANGES;
    let scratch = Scratch::new("alert");
    let changes = scratch.dir.dir().join("CHANGES-2026-12-14.md");
    std::fs::write(&changes, "# Changes in topic-a\n").expect("changes");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    harness.state_mut().app_mut().research_alert = Some(ResearchAlert {
        name: "topic-a".to_string(),
        changed: 2,
        changes_path: Some(changes),
        summary: None,
    });
    harness.run();
    harness.get_by_label("Scheduled update of topic-a: 2 items changed");
    harness.get_by_label(VIEW_CHANGES).click();
    harness.run();
    let app = harness.state().app();
    assert!(
        app.research_alert.is_none(),
        "the action dismisses the alert"
    );
    assert!(app.status.contains("topic-a"), "{}", app.status);
}

/// Write two captured web sources for item `name`.
fn write_sources(scratch: &Scratch, name: &str) {
    let dir = scratch
        .dir
        .dir()
        .join("research")
        .join(name)
        .join("sources");
    std::fs::create_dir_all(&dir).expect("sources dir");
    for (n, title, body) in [
        (1, "Overview", "Runtimes schedule tasks."),
        (
            2,
            "Benchmarks",
            "Tokio reached 1.2 million requests per second.",
        ),
    ] {
        std::fs::write(
            dir.join(format!("web-0{n}.md")),
            format!(
                "# Web source\n\n- URL: https://site{n}.example/a\n- Title: {title}\n\n\
                 ```text\n{body}\n```\n"
            ),
        )
        .expect("source");
    }
}

/// PR 263 review: opening another project's item of the same name shows
/// that item's sources; the Sources tab kept the first project's list
/// because its cache was keyed by the item name alone.
#[test]
fn test_research_view_sources_follow_the_open_report() {
    let first = Scratch::new("view-sources-a");
    let second = Scratch::new("view-sources-b");
    let (runtime, mut harness) = rig(first.dir.dir());
    write_sources(&first, "same-name");
    open_long_report(&first, &runtime, &mut harness, "same-name");
    harness.get_by_label("Sources").click();
    harness.run();
    harness.get_by_label("[#2] Benchmarks - site2.example - not cited");

    let dir = second.dir.dir().join("research/same-name/sources");
    std::fs::create_dir_all(&dir).expect("sources dir");
    std::fs::write(
        dir.join("web-01.md"),
        "# Web source\n\n- URL: https://other.example/a\n- Title: Elsewhere\n\n\
         ```text\nAnother project's text.\n```\n",
    )
    .expect("source");
    harness.state_mut().app_mut().cwd_path = second.dir.dir().to_path_buf();
    open_long_report(&second, &runtime, &mut harness, "same-name");
    harness.get_by_label("Sources").click();
    harness.run();
    assert!(
        harness.query_by_label_contains("Elsewhere").is_some(),
        "the second project's source is listed"
    );
    assert!(
        harness.query_by_label_contains("Benchmarks").is_none(),
        "the first project's sources are gone"
    );
}

/// Gap G4: the viewer's Sources tab lists the item's sources and shows one's
/// text; an answer in the Ask tab draws its citations as chips, flags one
/// outside the passages, and a chip opens its source.
#[test]
fn test_research_view_sources_and_ask_tabs() {
    use codemason_app_core::app::research_ask::{AskNotice, AskTurn};
    let scratch = Scratch::new("view-ask");
    let (runtime, mut harness) = rig(scratch.dir.dir());
    write_sources(&scratch, "ask-run");
    open_long_report(&scratch, &runtime, &mut harness, "ask-run");

    harness.get_by_label("Sources").click();
    harness.run();
    harness
        .get_by_label("[#2] Benchmarks - site2.example - not cited")
        .click();
    harness.run();
    assert!(
        harness
            .query_by_label_contains("1.2 million requests")
            .is_some(),
        "the selected source's text is shown"
    );

    harness.get_by_label("Ask").click();
    harness.run();
    let notice = AskNotice {
        root: scratch.dir.dir().join("research"),
        name: "ask-run".to_string(),
        question: "How fast was Tokio?".to_string(),
        result: Ok(AskTurn {
            question: "How fast was Tokio?".to_string(),
            answer: "It reached 1.2 million requests per second [#2] [#9].".to_string(),
            cited: vec![2, 9],
            unknown_citations: vec![9],
            covered: true,
            asked_at: chrono::Utc::now(),
        }),
    };
    runtime.block_on(
        harness
            .state_mut()
            .app_mut()
            .handle_event(Event::AgentNotice {
                session_id: String::new(),
                message: notice.to_notice(),
            }),
    );
    harness.run();
    harness.get_by_label("How fast was Tokio?");
    harness.get_by_label("[#9] not in sources");
    harness.get_by_label("[#2]").click();
    harness.run();
    harness.get_by_label("[#2] Benchmarks - site2.example - not cited");
    assert!(
        harness
            .query_by_label_contains("1.2 million requests per second.")
            .is_some(),
        "the chip opened its source"
    );
}

/// Gap G4: a question asked with no model selected reports why in the Ask
/// tab instead of hanging.
#[test]
fn test_research_view_ask_without_a_model_says_so() {
    use codemason_gui::dialogs::research_view_tabs::{ASK_BUTTON, ASK_FIELD_LABEL};
    let scratch = Scratch::new("view-ask-nomodel");
    let (runtime, mut harness) = rig(scratch.dir.dir());
    write_sources(&scratch, "ask-none");
    open_long_report(&scratch, &runtime, &mut harness, "ask-none");
    harness.state_mut().app_mut().session.selected_model = None;
    harness.get_by_label("Ask").click();
    harness.run();
    harness.get_by_label(ASK_FIELD_LABEL).click();
    harness.run();
    harness
        .get_by_label(ASK_FIELD_LABEL)
        .type_text("How fast was Tokio?");
    harness.run();
    harness.get_by_label(ASK_BUTTON).click();
    harness.run();
    assert!(
        harness
            .state()
            .app()
            .research_ask
            .error
            .as_deref()
            .is_some_and(|e| e.contains("no model selected")),
        "{:?}",
        harness.state().app().research_ask
    );
    assert!(
        harness
            .query_all_by_label_contains("no model selected")
            .next()
            .is_some(),
        "the Ask tab shows the error"
    );
}

/// Gap G5: a run waiting for plan review shows the plan dialog; Start
/// research sends the listed queries to the run and closes it.
#[test]
fn test_research_plan_dialog_approves_the_queries() {
    use codemason_app_core::app::research_plan::PendingPlan;
    use codemason_gui::dialogs::research_plan::{PLAN_TITLE, START_RESEARCH};
    use codemason_research::PlanDecision;
    let scratch = Scratch::new("plan-review");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    let (tx, mut rx) = tokio::sync::oneshot::channel();
    {
        let app = harness.state_mut().app_mut();
        app.research_plan_gates
            .lock()
            .expect("gates")
            .insert("runtimes".to_string(), tx);
        app.research_plan = Some(Box::new(PendingPlan {
            name: "runtimes".to_string(),
            topic: "rust async runtimes".to_string(),
            queries: "tokio\nsmol".to_string(),
        }));
    }
    harness.run();
    assert!(
        harness.query_all_by_label(PLAN_TITLE).next().is_some(),
        "the plan dialog is shown"
    );
    harness.get_by_label(START_RESEARCH).click();
    harness.run();
    assert_eq!(harness.state().app().research_plan, None);
    assert!(
        harness.query_all_by_label(PLAN_TITLE).next().is_none(),
        "the dialog closed"
    );
    assert_eq!(
        rx.try_recv().expect("the run got its decision"),
        PlanDecision::Approve(vec!["tokio".to_string(), "smol".to_string()])
    );
}

/// Write item `name` in collection `collection`, with a tag.
fn item_in(scratch: &Scratch, name: &str, collection: &str) {
    let dir = scratch.dir.dir().join("research").join(name);
    std::fs::create_dir_all(&dir).expect("research item dir");
    std::fs::write(
        dir.join("RESEARCH-2025-02-14.md"),
        format!(
            "---\nname: {name}\ntitle: {name}\ntopic: {name}\nstatus: completed\n\
             created: 2025-02-14T09:00:00Z\nmodified: 2025-02-14T09:00:00Z\n\
             collection: {collection}\ntags: \"rust\"\n---\n\n# {name}\n"
        ),
    )
    .expect("report");
}

/// Gap G6: the drawer lists the collections with their counts and filters
/// the table; the editor saves an edited and a new collection.
#[test]
fn test_research_list_collection_drawer_and_editor() {
    use codemason_gui::dialogs::research_collections::{
        ALL_RESEARCH, EDIT_COLLECTION, EDITOR_BACK, INSTRUCTIONS_FIELD, NAME_FIELD, NEW_COLLECTION,
        SAVE_COLLECTION,
    };
    use codemason_research::collection::{Collection, load, save};
    let scratch = Scratch::new("list-collections");
    let root = scratch.dir.dir().join("research");
    scratch.item("topic-a", "Topic A");
    item_in(&scratch, "topic-b", "science");
    save(
        &root,
        &Collection {
            name: "science".to_string(),
            ..Collection::default()
        },
    )
    .expect("collection");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    harness.get_by_label(&format!("{ALL_RESEARCH} (2)"));
    harness.get_by_label("science (1)").click();
    harness.run();
    assert!(
        harness
            .query_by_label(&format!("{MORE_LABEL} topic-a"))
            .is_none(),
        "the filter hides items outside the collection"
    );
    harness.get_by_label(&format!("{MORE_LABEL} topic-b"));
    // The tag chip of the listed item.
    harness.get_by_label("rust");

    harness.get_by_label(EDIT_COLLECTION).click();
    harness.run();
    harness.get_by_label(INSTRUCTIONS_FIELD).click();
    harness.run();
    harness
        .get_by_label(INSTRUCTIONS_FIELD)
        .type_text("Prefer reviews.");
    harness.run();
    harness.get_by_label(SAVE_COLLECTION).click();
    harness.run();
    assert_eq!(
        load(&root, "science").expect("saved").instructions,
        "Prefer reviews."
    );
    assert!(
        harness.query_by_label(EDITOR_BACK).is_none(),
        "a save returns to the table"
    );

    harness.get_by_label(NEW_COLLECTION).click();
    harness.run();
    harness.get_by_label(NAME_FIELD).click();
    harness.run();
    harness.get_by_label(NAME_FIELD).type_text("art");
    harness.run();
    harness.get_by_label(SAVE_COLLECTION).click();
    harness.run();
    assert_eq!(load(&root, "art").expect("created").name, "art");
    harness.get_by_label("art (0)");
}

/// PR 263 review: a chosen tag keeps its chip after switching to a
/// collection none of whose items carry it, so the filter can be cleared;
/// the table used to go empty with no chip to click.
#[test]
fn test_research_list_chosen_tag_chip_survives_a_collection_switch() {
    use codemason_research::collection::{Collection, save};
    let scratch = Scratch::new("list-tag-switch");
    let root = scratch.dir.dir().join("research");
    item_in(&scratch, "topic-b", "science");
    let dir = root.join("topic-c");
    std::fs::create_dir_all(&dir).expect("research item dir");
    std::fs::write(
        dir.join("RESEARCH-2025-02-14.md"),
        "---\nname: topic-c\ntitle: topic-c\ntopic: topic-c\nstatus: completed\n\
         created: 2025-02-14T09:00:00Z\nmodified: 2025-02-14T09:00:00Z\n\
         collection: history\n---\n\n# topic-c\n",
    )
    .expect("report");
    for name in ["science", "history"] {
        save(
            &root,
            &Collection {
                name: name.to_string(),
                ..Collection::default()
            },
        )
        .expect("collection");
    }
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    harness.get_by_label("science (1)").click();
    harness.run();
    harness.get_by_label("rust").click();
    harness.run();
    harness.get_by_label("history (1)").click();
    harness.run();
    assert!(
        harness
            .query_by_label(&format!("{MORE_LABEL} topic-c"))
            .is_none(),
        "the tag filter still applies"
    );
    harness.get_by_label("rust").click();
    harness.run();
    harness.get_by_label(&format!("{MORE_LABEL} topic-c"));
}

/// Gap G6: Move to collection... files the item under the chosen collection.
#[test]
fn test_research_list_move_to_collection() {
    use codemason_gui::dialogs::research_collections::MOVE_LABEL;
    use codemason_research::collection::{Collection, save};
    let scratch = Scratch::new("list-move");
    let root = scratch.dir.dir().join("research");
    scratch.item("topic-a", "Topic A");
    save(
        &root,
        &Collection {
            name: "science".to_string(),
            ..Collection::default()
        },
    )
    .expect("collection");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    harness
        .get_by_label(&format!("{MORE_LABEL} topic-a"))
        .click();
    harness.run();
    harness.get_by_label(MOVE_LABEL).click();
    harness.run();
    harness.get_by_label("science").click();
    harness.run();
    harness.get_by_label(CONFIRM_LABEL).click();
    harness.run();
    let report = root.join("topic-a/RESEARCH-2025-02-14.md");
    for _ in 0..600 {
        harness.run_steps(1);
        if std::fs::read_to_string(&report).is_ok_and(|text| text.contains("collection: science")) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!(
        "the item was not moved: {}",
        std::fs::read_to_string(&report).unwrap_or_default()
    );
}

/// Gap G6: in the smallest window the collections are chips above the table,
/// and they still filter it.
#[test]
fn test_research_list_collection_chips_in_a_small_window() {
    use codemason_research::collection::{Collection, save};
    let scratch = Scratch::new("list-collection-chips");
    scratch.item("topic-a", "Topic A");
    item_in(&scratch, "topic-b", "science");
    save(
        &scratch.dir.dir().join("research"),
        &Collection {
            name: "science".to_string(),
            ..Collection::default()
        },
    )
    .expect("collection");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    harness.set_size(egui::vec2(640.0, 480.0));
    harness.run();
    open_list(&mut harness);
    harness.get_by_label("science (1)").click();
    harness.run();
    assert!(
        harness
            .query_by_label(&format!("{MORE_LABEL} topic-a"))
            .is_none(),
        "the chip filters the table"
    );
    let dialog = harness
        .get_by_role_and_label(egui::accesskit::Role::Dialog, RESEARCH_LIST_TITLE)
        .rect();
    assert!(
        dialog.left() >= 0.0 && dialog.right() <= 640.0,
        "{dialog:?}"
    );
}

/// Gap G7: the Table tab shows a saved extraction table with its unverified
/// cell flagged, edits its columns, and Extract reports a missing model.
#[test]
fn test_research_view_table_tab() {
    use codemason_gui::dialogs::research_table_tab::{
        ADD_COLUMN, COLUMN_INSTRUCTION, COLUMN_NAME, EXTRACT_BUTTON, SAVE_COLUMN, UNVERIFIED,
    };
    let scratch = Scratch::new("view-table");
    let (runtime, mut harness) = rig(scratch.dir.dir());
    write_sources(&scratch, "table-run");
    std::fs::write(
        scratch.dir.dir().join("research/table-run/TABLE.json"),
        r#"{"columns":[{"name":"Speed","instruction":"How fast?"}],"rows":[
            {"source":1,"title":"Overview","url":"https://site1.example/a",
             "cells":[{"value":"fast","quote":"Runtimes schedule tasks.","verified":true}]},
            {"source":2,"title":"Benchmarks","url":"https://site2.example/a",
             "cells":[{"value":"2 million","quote":"made up","verified":false}]}]}"#,
    )
    .expect("table");
    open_long_report(&scratch, &runtime, &mut harness, "table-run");
    harness.state_mut().app_mut().session.selected_model = None;
    harness.get_by_label("Table").click();
    harness.run();
    harness.get_by_label("fast");
    harness.get_by_label(&format!("2 million, {UNVERIFIED}"));
    assert!(
        harness
            .query_by_label(&format!("fast, {UNVERIFIED}"))
            .is_none()
    );

    harness.get_by_label(ADD_COLUMN).click();
    harness.run();
    harness.get_by_label(COLUMN_NAME).click();
    harness.run();
    harness.get_by_label(COLUMN_NAME).type_text("Runtime");
    harness.run();
    harness.get_by_label(COLUMN_INSTRUCTION).click();
    harness.run();
    harness
        .get_by_label(COLUMN_INSTRUCTION)
        .type_text("Which runtime?");
    harness.run();
    harness.get_by_label(SAVE_COLUMN).click();
    harness.run();
    harness.get_by_label("Runtime");
    harness.get_by_label(EXTRACT_BUTTON).click();
    harness.run();
    let state = &harness.state().app().research_extract;
    assert!(
        state
            .error
            .as_deref()
            .is_some_and(|e| e.contains("no model selected")),
        "{state:?}"
    );
}

/// Gap G3: the schedule form's Custom segment takes a schedule expression,
/// previews its next run, and refuses to confirm one the scheduler would
/// not take.
#[test]
fn test_research_list_schedule_form_takes_a_custom_expression() {
    use codemason_gui::dialogs::research_list::{
        CUSTOM_CADENCE, CUSTOM_SCHEDULE_LABEL, SCHEDULE_LABEL,
    };
    let scratch = Scratch::new("list-schedule-custom");
    scratch.item("topic-a", "Topic A");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    harness
        .get_by_label(&format!("{MORE_LABEL} topic-a"))
        .click();
    harness.run();
    harness.get_by_label(SCHEDULE_LABEL).click();
    harness.run();
    harness.get_by_label(CUSTOM_CADENCE).click();
    harness.run();
    harness.get_by_label(CUSTOM_SCHEDULE_LABEL).click();
    harness.run();
    harness
        .get_by_label(CUSTOM_SCHEDULE_LABEL)
        .type_text("sometimes");
    harness.run();
    harness.get_by_label(CONFIRM_LABEL).click();
    harness.run();
    assert!(
        harness.state().app().research_schedules().is_empty(),
        "an expression the scheduler refuses is not confirmed"
    );
    harness.get_by_label(CUSTOM_SCHEDULE_LABEL).click();
    harness.run();
    for _ in 0.."sometimes".len() {
        harness.key_press(egui::Key::Backspace);
    }
    harness.run();
    harness
        .get_by_label(CUSTOM_SCHEDULE_LABEL)
        .type_text("every 12h");
    harness.run();
    assert!(
        harness.query_by_label_contains("Next run: ").is_some(),
        "the field previews the next run"
    );
    harness.get_by_label(CONFIRM_LABEL).click();
    harness.run();
    let row = harness
        .state()
        .app()
        .storage
        .get_cron_event("research-topic-a")
        .expect("read")
        .expect("the form stored a schedule");
    assert_eq!(row.schedule_raw, "every 12h");
}

/// Gap G6: the collection editor's pinned sources are an editable list: a
/// source added in the last row is saved, and a row's remove button drops it.
#[test]
fn test_research_list_collection_editor_pins_sources() {
    use codemason_gui::dialogs::research_collections::{
        ADD_PINNED, EDIT_COLLECTION, SAVE_COLLECTION,
    };
    use codemason_gui::material::editable::remove_label;
    use codemason_research::collection::{Collection, load, save};
    let scratch = Scratch::new("list-collection-pins");
    let root = scratch.dir.dir().join("research");
    item_in(&scratch, "topic-b", "science");
    save(
        &root,
        &Collection {
            name: "science".to_string(),
            pinned_sources: vec!["https://old.example".to_string()],
            ..Collection::default()
        },
    )
    .expect("collection");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    harness.get_by_label("science (1)").click();
    harness.run();
    harness.get_by_label(EDIT_COLLECTION).click();
    harness.run();
    harness
        .get_by_label(&remove_label("https://old.example"))
        .click();
    harness.run();
    harness.get_by_label(ADD_PINNED).click();
    harness.run();
    harness
        .get_by_label(ADD_PINNED)
        .type_text("https://new.example");
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    harness.get_by_label(SAVE_COLLECTION).click();
    harness.run();
    assert_eq!(
        load(&root, "science").expect("saved").pinned_sources,
        vec!["https://new.example".to_string()]
    );
}

/// Gap G5: the plan dialog's queries are an editable list: a removed query
/// is not searched and an added one is.
#[test]
fn test_research_plan_dialog_edits_the_query_list() {
    use codemason_app_core::app::research_plan::PendingPlan;
    use codemason_gui::dialogs::research_plan::{ADD_QUERY, START_RESEARCH};
    use codemason_gui::material::editable::remove_label;
    use codemason_research::PlanDecision;
    let scratch = Scratch::new("plan-review-list");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    let (tx, mut rx) = tokio::sync::oneshot::channel();
    {
        let app = harness.state_mut().app_mut();
        app.research_plan_gates
            .lock()
            .expect("gates")
            .insert("runtimes".to_string(), tx);
        app.research_plan = Some(Box::new(PendingPlan {
            name: "runtimes".to_string(),
            topic: "rust async runtimes".to_string(),
            queries: "tokio\nsmol".to_string(),
        }));
    }
    harness.run();
    harness.get_by_label(&remove_label("smol")).click();
    harness.run();
    harness.get_by_label(ADD_QUERY).click();
    harness.run();
    harness.get_by_label(ADD_QUERY).type_text("glommio");
    harness.run();
    harness.get_by_label(START_RESEARCH).click();
    harness.run();
    assert_eq!(
        rx.try_recv().expect("the run got its decision"),
        PlanDecision::Approve(vec!["tokio".to_string(), "glommio".to_string()])
    );
}

/// Gap G7: the Table tab's Export CSV writes the loaded table to the item's
/// `export/` folder and shows the path.
#[test]
fn test_research_view_table_tab_exports_csv() {
    use codemason_gui::dialogs::research_table_tab::EXPORT_CSV;
    let scratch = Scratch::new("view-table-csv");
    let (runtime, mut harness) = rig(scratch.dir.dir());
    write_sources(&scratch, "table-run");
    std::fs::write(
        scratch.dir.dir().join("research/table-run/TABLE.json"),
        r#"{"columns":[{"name":"Speed","instruction":"How fast?"}],"rows":[
            {"source":1,"title":"Overview","url":"https://site1.example/a",
             "cells":[{"value":"fast","quote":"Runtimes schedule tasks.","verified":true}]}]}"#,
    )
    .expect("table");
    open_long_report(&scratch, &runtime, &mut harness, "table-run");
    harness.get_by_label("Table").click();
    harness.run();
    harness.get_by_label(EXPORT_CSV).click();
    harness.run();
    // Joined one component at a time, as the app builds it, so the shown
    // path matches on Windows too (a `research/table-run/export` literal
    // keeps its forward slashes there).
    let csv = scratch
        .dir
        .dir()
        .join("research")
        .join("table-run")
        .join("export")
        .join(format!(
            "TABLE-{}.csv",
            chrono::Utc::now().format("%Y-%m-%d")
        ));
    let text = std::fs::read_to_string(&csv).expect("the CSV was written");
    assert!(text.contains("fast"), "{text}");
    assert!(
        harness
            .query_by_label_contains(&format!("Saved as {}", csv.display()))
            .is_some(),
        "the tab shows the path"
    );
}
