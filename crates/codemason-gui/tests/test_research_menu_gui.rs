//! Tests for the Research menu: the ribbon's Research tab after Spec and
//! before Help, its two entries (Create, List), and the dialog Create opens.
//!
//! Create's dialog is one short screen; `test_research_create_dialog.rs` tests
//! its fields, and this file what it does in the window. Start hands the values to `App::research_create_from_menu`, which
//! starts the run. List reports the research items in the message window.
//!
//! Research items are written into a `target/temp` scratch tree (never the
//! repository), and the App's working directory points at it, so each test owns
//! every item it asserts on.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::status_text;
use codemason_gui::Shell;
use codemason_gui::dialogs::research_create::{
    CANCEL_CREATE, CUSTOM_SPAN_LABEL, NAME_LABEL, OK_CREATE, OPTIONS_LABEL, PUBLISHED_LABEL,
    RESEARCH_CREATE_TITLE, TOPIC_LABEL, is_open as create_open,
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

/// R-36: the dialog opens on the topic (the name is suggested from it). The
/// fields run from the type down to the name, which is one of the Options.
#[test]
fn test_research_create_opens_with_topic_then_name_under_options() {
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
    let tops = ["Comparison", TOPIC_LABEL, "Deep", PUBLISHED_LABEL].map(|label| {
        let field = harness.get_by_label(label);
        field.rect().top()
    });
    let options = harness.get_by_label(OPTIONS_LABEL).rect().top();
    let name = harness.get_by_label(NAME_LABEL).rect().top();
    assert!(tops.is_sorted(), "{tops:?}");
    assert!(tops[3] < options && options < name, "{options} {name}");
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

/// Choose a custom time span and type `span` into its field.
fn type_custom_span(harness: &mut Harness<'static, Shell>, span: &str) {
    harness
        .get_by_role_and_label(Role::ComboBox, PUBLISHED_LABEL)
        .click();
    harness.run();
    // The last entry of a menu that scrolls.
    let custom = harness.get_by_role_and_label(Role::MenuItem, "Custom");
    custom.scroll_to_me();
    harness.run();
    harness
        .get_by_role_and_label(Role::MenuItem, "Custom")
        .click();
    harness.run();
    harness.get_by_label(CUSTOM_SPAN_LABEL).type_text(span);
    harness.run();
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
    harness.get_by_label(TOPIC_LABEL).click();
    harness.run();
    harness.get_by_label(TOPIC_LABEL).type_text("Rust async");
    harness.run();
    let start_is_disabled = |harness: &Harness<'static, Shell>| {
        let start = harness.get_by_label(OK_CREATE);
        start.accesskit_node().is_disabled()
    };
    assert!(!start_is_disabled(&harness), "the form is complete");
    // `--age` takes a span, so the command refuses "3x" and the dialog says so
    // before anything is started.
    type_custom_span(&mut harness, "3x");
    assert!(
        start_is_disabled(&harness),
        "an unusable option keeps Start disabled"
    );
    // The message says why it is refused, as a typed command's refusal does.
    assert!(
        harness
            .query_all_by_label("Unknown unit x: expected d (days), m (months), or y (years).")
            .next()
            .is_some(),
        "the dialog says why the value is refused"
    );
}

/// R-43: the Create dialog's footer is fixed under a body that scrolls, so at
/// the smallest window the shell runs in, with the Options open, Start and
/// Cancel are on screen inside the dialog.
#[test]
fn test_research_create_actions_stay_in_view_at_the_smallest_window() {
    let scratch = Scratch::new("create-smallest");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    harness.set_size(egui::vec2(640.0, 480.0));
    harness.run();
    open_entry(&mut harness, "Create");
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
    type_custom_span(&mut harness, &"3x ".repeat(2000));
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
    // The depth is picked rather than typed, so a value the command would
    // refuse cannot be entered.
    harness.get_by_label("Deep").click();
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
    assert_eq!(
        app.status,
        status_text::RESEARCH_CARD_NO_COMMAND,
        "a line that is not a /research command is refused"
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
/// its cadence and notify choice become a scheduled research job; the row then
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
        .app_job("research-topic-a")
        .expect("read")
        .expect("the form stored a schedule");
    assert_eq!(row.schedule, "every 7d");
    assert_eq!(
        agent_and_prompt(&row).1,
        "/research update topic-a --notify-always"
    );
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
    const WARNING: &str = "This runs monthly but reads only the last 7 days.";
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
    let row = row.app_job("research-topic-a").expect("read");
    assert_eq!(row.expect("stored").schedule, "every 30d");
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
        directory: None,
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

/// The alert of another project names it and cannot open anything here.
#[test]
fn test_research_alert_of_another_project_only_dismisses() {
    use codemason_app_core::app::research_schedule::ResearchAlert;
    use codemason_gui::dialogs::research_alert::{DISMISS, VIEW_CHANGES};
    let scratch = Scratch::new("alert-elsewhere");
    let other = scratch.dir.dir().join("other");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    harness.state_mut().app_mut().research_alert = Some(ResearchAlert {
        name: "topic-a".to_string(),
        changed: 2,
        changes_path: Some(other.join("research/topic-a/CHANGES-2026-12-14.md")),
        summary: None,
        directory: Some(other.clone()),
    });
    harness.run();
    let line = "Scheduled update of topic-a: 2 items changed";
    harness.get_by_label(&format!("{line} (in {})", other.display()));
    assert!(harness.query_by_label(VIEW_CHANGES).is_none());
    harness.get_by_label(DISMISS).click();
    harness.run();
    assert!(harness.state().app().research_alert.is_none());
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
    use codemason_app_core::app::research_plan::{PendingPlan, PlanKey};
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
            .insert(PlanKey::new("/project".as_ref(), "runtimes"), tx);
        app.research_plan = Some(Box::new(PendingPlan {
            project: "/project".to_string(),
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
        .app_job("research-topic-a")
        .expect("read")
        .expect("the form stored a schedule");
    assert_eq!(row.schedule, "every 12h");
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

/// Let a run of each of two projects wait for the review of its plan.
fn two_waiting_plans(
    runtime: &tokio::runtime::Runtime,
    harness: &mut Harness<'static, Shell>,
) -> [tokio::task::JoinHandle<codemason_research::PlanDecision>; 2] {
    use codemason_app_core::app::research_plan::{AppPlanGate, RESEARCH_PLAN_PREFIX};
    use codemason_research::{PlanGate, PlanProposal};
    use codemason_types::event::Event;
    let app = harness.state_mut().app_mut();
    let mut events = app.event_bus.subscribe();
    [("/p1", "tokio"), ("/p2", "smol")].map(|(project, query)| {
        let gate = AppPlanGate {
            gates: app.research_plan_gates.clone(),
            event_bus: app.event_bus.clone(),
            project: project.into(),
        };
        let proposal = PlanProposal {
            name: "runtimes".to_string(),
            topic: "rust async runtimes".to_string(),
            queries: vec![query.to_string()],
        };
        let run = runtime.spawn(async move { gate.review(proposal).await });
        runtime.block_on(async {
            // The app publishes others too, such as what it found out about
            // the project.
            let plan = loop {
                let event = events.recv().await.expect("the plan is published");
                if matches!(&event, Event::AgentNotice { message, .. }
                    if message.starts_with(RESEARCH_PLAN_PREFIX))
                {
                    break event;
                }
            };
            app.handle_event(plan).await;
        });
        run
    })
}

/// Draw for longer than a plan that has just appeared takes no answer.
fn settle_plan(harness: &mut Harness<'static, Shell>) {
    harness.run_steps(4);
}

/// The queries of the plan on screen.
fn plan_on_screen<'a>(harness: &'a Harness<'static, Shell>) -> Option<&'a str> {
    let plan = harness.state().app().research_plan.as_ref();
    plan.map(|plan| plan.queries.as_str())
}

/// The second press of a double click does not answer the next plan, which
/// nobody has read. A click after a moment does.
#[test]
fn test_research_plan_dialog_double_click_answers_one_plan() {
    use codemason_gui::dialogs::research_plan::{CANCEL_RUN, START_RESEARCH};
    use codemason_research::PlanDecision;
    for (label, searched) in [(START_RESEARCH, true), (CANCEL_RUN, false)] {
        let scratch = Scratch::new("plan-review-double-click");
        let (runtime, mut harness) = rig(scratch.dir.dir());
        let [first, second] = two_waiting_plans(&runtime, &mut harness);
        settle_plan(&mut harness);
        let decision = |query: &str| {
            if searched {
                PlanDecision::Approve(vec![query.to_string()])
            } else {
                PlanDecision::Cancel
            }
        };
        harness.get_by_label(label).click();
        harness.run_steps(1);
        assert_eq!(runtime.block_on(first).expect("run"), decision("tokio"));
        assert_eq!(plan_on_screen(&harness), Some("smol"));
        // The dialog is drawn once with the next plan before the second press.
        harness.run_steps(1);
        harness.get_by_label(label).click();
        harness.run_steps(1);
        assert_eq!(plan_on_screen(&harness), Some("smol"), "{label}");
        assert!(!second.is_finished(), "{label}: the next plan still waits");

        settle_plan(&mut harness);
        harness.get_by_label(label).click();
        harness.run_steps(1);
        assert_eq!(plan_on_screen(&harness), None, "{label}");
        assert_eq!(runtime.block_on(second).expect("run"), decision("smol"));
    }
}

/// Enter held on a button answers one plan, however long it is held.
#[test]
fn test_research_plan_dialog_held_enter_answers_one_plan() {
    use codemason_gui::dialogs::research_plan::START_RESEARCH;
    use codemason_research::PlanDecision;
    let scratch = Scratch::new("plan-review-held-enter");
    let (runtime, mut harness) = rig(scratch.dir.dir());
    let [first, second] = two_waiting_plans(&runtime, &mut harness);
    settle_plan(&mut harness);
    harness.get_by_label(START_RESEARCH).focus();
    harness.run_steps(1);
    for _ in 0..12 {
        harness.key_down(egui::Key::Enter);
        harness.run_steps(1);
    }
    harness.key_up(egui::Key::Enter);
    harness.key_press(egui::Key::Enter);
    harness.run_steps(1);
    assert_eq!(
        runtime.block_on(first).expect("run"),
        PlanDecision::Approve(vec!["tokio".to_string()])
    );
    assert_eq!(plan_on_screen(&harness), Some("smol"));
    assert!(!second.is_finished(), "the next plan still waits");

    harness.get_by_label(START_RESEARCH).click();
    harness.run_steps(1);
    assert_eq!(
        runtime.block_on(second).expect("run"),
        PlanDecision::Approve(vec!["smol".to_string()])
    );
}

/// Put `draft` into the prompt, focused, of an App that could send it.
fn write_draft(harness: &mut Harness<'static, Shell>, draft: &str) {
    use codemason_app_core::app::{ConfiguredProvider, ProviderSource};
    let app = harness.state_mut().app_mut();
    app.configured_provider = Some(ConfiguredProvider {
        id: "test".to_string(),
        name: "test".to_string(),
        source: ProviderSource::Database,
    });
    app.session.selected_model = Some("unregistered-test-model".to_string());
    app.session.input = draft.to_string();
    app.session.input_cursor = draft.chars().count();
    let prompt = codemason_gui::panels::prompt::prompt_id(&harness.ctx);
    harness.ctx.memory_mut(|m| m.request_focus(prompt));
    harness.run_steps(2);
}

/// The draft is in the prompt and no message was sent.
fn assert_draft(harness: &Harness<'static, Shell>, draft: &str, when: &str) {
    let session = &harness.state().app().session;
    assert_eq!(session.input, draft, "{when}");
    let sent = session
        .messages
        .iter()
        .filter(|message| message.role == codemason_agent::message::Role::User);
    assert_eq!(sent.count(), 0, "{when}");
}

/// The keys are the plan dialog's while it is open: what is typed does not
/// change the draft behind it, and the Enter that presses a button does not
/// send the draft, however long it is held.
#[test]
fn test_research_plan_dialog_leaves_the_draft() {
    use codemason_gui::dialogs::research_plan::{CANCEL_RUN, START_RESEARCH};
    use codemason_research::PlanDecision;
    for (label, decision) in [
        (
            START_RESEARCH,
            PlanDecision::Approve(vec!["tokio".to_string()]),
        ),
        (CANCEL_RUN, PlanDecision::Cancel),
    ] {
        let scratch = Scratch::new("plan-review-draft");
        let (runtime, mut harness) = rig(scratch.dir.dir());
        write_draft(&mut harness, "my draft");
        let [first, _second] = two_waiting_plans(&runtime, &mut harness);
        settle_plan(&mut harness);
        harness.event(egui::Event::Text("x".to_string()));
        harness.run_steps(2);
        assert_draft(&harness, "my draft", "typed behind the dialog");
        harness.key_press(egui::Key::Backspace);
        harness.key_press(egui::Key::Enter);
        harness.run_steps(2);
        assert_draft(&harness, "my draft", "Enter on nothing");
        assert_eq!(plan_on_screen(&harness), Some("tokio"));

        harness.get_by_label(label).focus();
        harness.run_steps(1);
        harness.event(egui::Event::Text("y".to_string()));
        harness.run_steps(1);
        assert_draft(&harness, "my draft", "typed on a button");
        harness.key_down(egui::Key::Enter);
        harness.run_steps(1);
        assert_eq!(runtime.block_on(first).expect("run"), decision);
        assert_draft(&harness, "my draft", "Enter on the button");
        assert_eq!(plan_on_screen(&harness), Some("smol"));

        // The last plan is answered with an Enter that is held.
        harness.key_up(egui::Key::Enter);
        settle_plan(&mut harness);
        harness.get_by_label(label).focus();
        harness.run_steps(1);
        for _ in 0..6 {
            harness.key_down(egui::Key::Enter);
            harness.run_steps(1);
        }
        assert_eq!(plan_on_screen(&harness), None);
        assert_draft(&harness, "my draft", "a held Enter");
        harness.key_up(egui::Key::Enter);
        harness.run_steps(2);

        // The prompt has the keyboard again.
        harness.event(egui::Event::Text("!".to_string()));
        harness.run_steps(2);
        assert_draft(&harness, "my draft!", "typed after the dialog");
    }
}

/// A second plan is shown when the first is decided, without what was being
/// typed for the first.
#[test]
fn test_research_plan_dialog_shows_the_next_plan() {
    use codemason_gui::dialogs::research_plan::{ADD_QUERY, PLAN_TITLE, START_RESEARCH};
    use codemason_gui::material::editable::remove_label;
    use codemason_research::PlanDecision;
    let scratch = Scratch::new("plan-review-next");
    let (runtime, mut harness) = rig(scratch.dir.dir());
    let runs = two_waiting_plans(&runtime, &mut harness);
    harness.run();
    harness.get_by_label(ADD_QUERY).click();
    harness.run();
    harness.get_by_label(ADD_QUERY).type_text("half typed");
    harness.run();
    assert!(
        harness
            .query_all_by_label(&remove_label("tokio"))
            .next()
            .is_some()
    );

    // As `/research plan` or the end of the run does, while the field still
    // holds the keyboard.
    harness
        .state_mut()
        .app_mut()
        .research_plan_from_dialog(false);
    harness.run();
    let [first, second] = runs;
    assert_eq!(runtime.block_on(first).expect("run"), PlanDecision::Cancel);
    assert!(harness.query_all_by_label(PLAN_TITLE).next().is_some());
    assert!(
        harness
            .query_all_by_label(&remove_label("smol"))
            .next()
            .is_some()
    );
    harness.get_by_label(START_RESEARCH).click();
    harness.run();
    assert_eq!(
        runtime.block_on(second).expect("run"),
        PlanDecision::Approve(vec!["smol".to_string()])
    );
    assert_eq!(harness.state().app().research_plan, None);
}

/// Gap G5: the plan dialog's queries are an editable list: a removed query
/// is not searched and an added one is.
#[test]
fn test_research_plan_dialog_edits_the_query_list() {
    use codemason_app_core::app::research_plan::{PendingPlan, PlanKey};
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
            .insert(PlanKey::new("/project".as_ref(), "runtimes"), tx);
        app.research_plan = Some(Box::new(PendingPlan {
            project: "/project".to_string(),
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

#[path = "support_research_runs.rs"]
mod runs;

/// Put the card of a finished tracker run of item `topic-a` in the transcript.
/// Its folder is under `root`, and it wrote `UPDATE-2026-12-24.md`.
fn finished_tracker(
    runtime: &tokio::runtime::Runtime,
    harness: &mut Harness<'static, Shell>,
    root: &std::path::Path,
) {
    use codemason_app_core::app::research_review_edit::ResearchKind;
    use codemason_app_core::research_progress::{SessionPhase, encode_cluster_progress_event};
    let message = encode_cluster_progress_event(
        "topic-a",
        "Topic A",
        SessionPhase::Setup,
        "done",
        "workspace ready",
    );
    let app = harness.state_mut().app_mut();
    runtime.block_on(app.handle_event(Event::AgentNotice {
        session_id: "s".to_string(),
        message,
    }));
    let mut run = runs::begun(ResearchKind::Track, "topic-a", "Topic A");
    runs::reach(&mut run, 5);
    let run = runs::finished(run, "1 added", Some("UPDATE-2026-12-24.md"));
    show_run(harness, root, run);
}

/// Put `run` in the place of the card of `topic-a`, with its folder under `root`.
fn show_run(
    harness: &mut Harness<'static, Shell>,
    root: &std::path::Path,
    mut run: codemason_app_core::research_progress::ResearchProgress,
) {
    let app = harness.state_mut().app_mut();
    run.name = "topic-a".to_string();
    run.research_root = Some(root.join("research"));
    let tracker = app.research_progress.iter_mut();
    let tracker = tracker.into_iter().find(|run| run.name == "topic-a");
    *tracker.expect("the run's tracker") = run;
    harness.run_steps(5);
}

/// The newsletter opens from the folder of the run, wherever the window's own
/// project is by then.
#[test]
fn test_research_card_opens_the_newsletter_of_its_run() {
    use codemason_gui::panels::research_widget::OPEN_NEWSLETTER_LABEL;
    let scratch = Scratch::new("card-newsletter");
    let elsewhere = Scratch::new("card-newsletter-elsewhere");
    scratch.item("topic-a", "Topic A");
    let file = scratch
        .dir
        .dir()
        .join("research/topic-a/UPDATE-2026-12-24.md");
    std::fs::write(&file, "---\nname: topic-a\n---\n# One new item\n").expect("newsletter");
    let (runtime, mut harness) = rig(elsewhere.dir.dir());
    finished_tracker(&runtime, &mut harness, scratch.dir.dir());
    let mut bus = harness.state().app().event_bus.subscribe();
    harness.get_by_label(OPEN_NEWSLETTER_LABEL).click();
    harness.run_steps(3);
    let event = wait_for(&mut bus, |event| {
        matches!(event, Event::OpenResearchView { .. })
    });
    let Event::OpenResearchView { path, markdown, .. } = event else {
        unreachable!("the waiter matched an open-research-view event");
    };
    assert_eq!(path, file);
    assert!(markdown.contains("# One new item"), "{markdown}");
}

/// Schedule on the card opens the List's schedule form for the card's item, and
/// the form knows the item's recorded command once the rows are read.
#[test]
fn test_research_card_schedule_opens_the_schedule_form() {
    use codemason_gui::panels::research_widget::SCHEDULE_LABEL;
    let scratch = Scratch::new("card-schedule");
    let line = "/research create topic-a Topic A --type track --age 1d";
    item_with(&scratch, "topic-a", "completed", Some(line));
    let (runtime, mut harness) = rig(scratch.dir.dir());
    finished_tracker(&runtime, &mut harness, scratch.dir.dir());
    harness.get_by_label(SCHEDULE_LABEL).click();
    harness.run_steps(1);
    wait_for_rows(&mut harness);
    harness.get_by_label("Weekly").click();
    harness.run();
    // A week is longer than the span of a day.
    harness.get_by_label("This runs weekly but reads only the last day.");
    harness.get_by_label(CONFIRM_LABEL).click();
    harness.run();
    let storage = &harness.state().app().storage;
    let row = storage.app_job("research-topic-a").expect("read");
    assert_eq!(row.expect("a schedule").schedule, "every 7d");
}

/// Press `button` and check that it starts the file manager on `folder`. What
/// egui's own `open_url` starts is a web browser, which shows no folder.
fn assert_opens_folder(
    harness: &mut Harness<'static, Shell>,
    button: &str,
    folder: &std::path::Path,
) {
    use codemason_app_core::open_in::{LaunchEnv, OpenTarget, launch_spec};
    harness.state_mut().app_mut().sidebar.launch_log = Some(Vec::new());
    harness.get_by_label(button).click();
    for _ in 0..3 {
        harness.step();
        let commands = &harness.output().platform_output.commands;
        let opens_url = |c: &egui::OutputCommand| matches!(c, egui::OutputCommand::OpenUrl(_));
        assert!(!commands.iter().any(opens_url), "{commands:?}");
    }
    let started = harness.state().app().sidebar.launch_log.clone();
    let wanted = launch_spec(OpenTarget::FileManager, folder, &LaunchEnv::current());
    assert_eq!(started, Some(vec![wanted.expect("a file manager")]));
}

/// The folder buttons of the list and the viewer, and a folder that is gone.
#[test]
fn test_every_open_folder_button_starts_the_file_manager() {
    let scratch = Scratch::new("open-folder");
    three_types(&scratch);
    let research = scratch.dir.dir().join("research");
    let (runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    open_menu(&mut harness, "a-report");
    assert_opens_folder(&mut harness, "Open folder", &research.join("a-report"));

    let (_, mut harness) = {
        let (_, mut harness) = rig(scratch.dir.dir());
        open_long_report(&scratch, &runtime, &mut harness, "a-view");
        ((), harness)
    };
    let folder = research.join("a-view");
    assert_opens_folder(&mut harness, "Open folder", &folder);

    let app = harness.state_mut().app_mut();
    app.sidebar.launch_log = Some(Vec::new());
    app.open_folder(&research.join("gone"));
    assert_eq!(app.sidebar.launch_log, Some(Vec::new()));
    assert!(
        app.status.contains(status_text::FOLDER_MISSING),
        "{}",
        app.status
    );
}

/// The report and the folder are those of the run too, and a schedule, which
/// runs in the window's project, is not made for an item that is elsewhere.
#[test]
fn test_research_card_stays_in_the_folder_of_its_run() {
    use codemason_gui::panels::research_widget::{
        OPEN_FOLDER_LABEL, OPEN_REPORT_LABEL, SCHEDULE_LABEL,
    };
    let scratch = Scratch::new("card-folder");
    let elsewhere = Scratch::new("card-folder-elsewhere");
    scratch.item("topic-a", "Topic A");
    // The window's project has an item of the same name.
    elsewhere.item("topic-a", "Another topic");
    let folder = scratch.dir.dir().join("research").join("topic-a");
    let file = folder.join("RESEARCH-2026-12-24.md");
    std::fs::write(&file, "---\nname: topic-a\n---\n# Of the run\n").expect("report");
    let (runtime, mut harness) = rig(elsewhere.dir.dir());
    finished_tracker(&runtime, &mut harness, scratch.dir.dir());

    assert_opens_folder(&mut harness, OPEN_FOLDER_LABEL, &folder);

    harness.get_by_label(SCHEDULE_LABEL).click();
    harness.run_steps(3);
    assert!(harness.query_by_label("Weekly").is_none(), "no form");
    let status = harness.state().app().status.clone();
    assert_eq!(status, status_text::research_elsewhere("topic-a"));

    // The first run of a tracker, which has the report to open. A card without
    // the name of its file opens the newest one of its folder.
    for open in [Some("RESEARCH-2026-12-24.md".to_string()), None] {
        let app = harness.state_mut().app_mut();
        let run = app.research_progress.iter_mut();
        let run = run.into_iter().find(|run| run.name == "topic-a");
        let recipe = run.and_then(|run| run.recipe.as_mut());
        recipe.expect("its stages").open = open;
        harness.run_steps(3);
        let mut bus = harness.state().app().event_bus.subscribe();
        harness.get_by_label(OPEN_REPORT_LABEL).click();
        harness.run_steps(3);
        let event = wait_for(&mut bus, |event| {
            matches!(event, Event::OpenResearchView { .. })
        });
        let Event::OpenResearchView { path, .. } = event else {
            unreachable!("the waiter matched an open-research-view event");
        };
        assert_eq!(path, file);
    }
}

/// Every file and folder under `dir`, with the text of the files.
fn tree(dir: &std::path::Path) -> Vec<(std::path::PathBuf, String)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).expect("a folder").flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(tree(&path));
        }
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        found.push((path, text));
    }
    found.sort();
    found
}

/// The cards whose buttons start something in the window's project, with the
/// button: each recorded command that Retry can repeat, and the other three.
fn starting_cards() -> Vec<(
    codemason_app_core::research_progress::ResearchProgress,
    &'static str,
)> {
    use codemason_gui::panels::research_widget::{
        BUILD_DECK_LABEL, CONTINUE_LABEL, RETRY_LABEL, SCHEDULE_LABEL,
    };
    let failed = |line: &str| runs::failed(runs::report().with_invocation(line), "no model");
    let news = Some("UPDATE-2026-12-24.md");
    vec![
        (runs::finished_report(20, 145), BUILD_DECK_LABEL),
        (failed("/research create topic-a Topic A"), RETRY_LABEL),
        (failed("/research create topic-b Topic B"), RETRY_LABEL),
        (failed("/research update topic-a"), RETRY_LABEL),
        (failed("/research update topic-a --type track"), RETRY_LABEL),
        (failed("/research continue topic-a"), RETRY_LABEL),
        (failed("/research deck topic-a"), RETRY_LABEL),
        (runs::stopped(runs::report()), CONTINUE_LABEL),
        (
            runs::finished(runs::tracker(), "1 added", news),
            SCHEDULE_LABEL,
        ),
    ]
}

/// The window's project can have an item of the same name. A button on the card
/// of a run of another project starts nothing there and changes nothing.
#[test]
fn test_research_card_of_another_project_starts_nothing() {
    let mut wrong = Vec::new();
    for (at, (run, label)) in starting_cards().into_iter().enumerate() {
        let scratch = Scratch::new(&format!("card-there-{at}"));
        let elsewhere = Scratch::new(&format!("card-here-{at}"));
        scratch.item("topic-a", "Topic A");
        let line = "/research create topic-a Another topic";
        item_with(&elsewhere, "topic-a", "completed", Some(line));
        let case = format!("{label}: {:?}", run.invocation);
        let (runtime, mut harness) = rig(elsewhere.dir.dir());
        finished_tracker(&runtime, &mut harness, scratch.dir.dir());
        show_run(&mut harness, scratch.dir.dir(), run);
        let cards = format!("{:?}", harness.state().app().research_progress);
        let (here, there) = (tree(elsewhere.dir.dir()), tree(scratch.dir.dir()));

        harness.get_by_label(label).click();
        harness.run_steps(5);
        let settle = std::time::Duration::from_millis(100);
        runtime.block_on(async { tokio::time::sleep(settle).await });
        harness.run_steps(5);

        let app = harness.state().app();
        for (holds, what) in [
            (
                app.status == status_text::research_elsewhere("topic-a"),
                "it is refused",
            ),
            (
                format!("{:?}", app.research_progress) == cards,
                "no run starts",
            ),
            (
                tree(elsewhere.dir.dir()) == here,
                "the window's project is as it was",
            ),
            (
                tree(scratch.dir.dir()) == there,
                "the run's project is as it was",
            ),
            (harness.query_by_label("Weekly").is_none(), "no form opens"),
        ] {
            if !holds {
                wrong.push(format!("{case}: not true that {what}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The same buttons go on working in the project of the run.
#[test]
fn test_research_card_starts_runs_in_its_own_project() {
    use codemason_gui::panels::research_widget::SCHEDULE_LABEL;
    for (at, (run, label)) in starting_cards().into_iter().enumerate() {
        let scratch = Scratch::new(&format!("card-own-{at}"));
        let line = "/research create topic-a Topic A";
        item_with(&scratch, "topic-a", "completed", Some(line));
        let case = format!("{label}: {:?}", run.invocation);
        let (runtime, mut harness) = rig(scratch.dir.dir());
        finished_tracker(&runtime, &mut harness, scratch.dir.dir());
        show_run(&mut harness, scratch.dir.dir(), run);
        let cards = format!("{:?}", harness.state().app().research_progress);
        harness.get_by_label(label).click();
        harness.run_steps(3);
        if label == SCHEDULE_LABEL {
            wait_for_rows(&mut harness);
            assert!(harness.query_by_label("Weekly").is_some(), "{case}");
            continue;
        }
        let app = harness.state().app();
        assert!(
            !app.status.contains(status_text::RESEARCH_ELSEWHERE),
            "{case}"
        );
        let after = format!("{:?}", app.research_progress);
        assert_ne!(after, cards, "{case}: a run was started or refused");
    }
}

/// What the viewer's buttons do in the project of the window, with the presses
/// that do it: the tab to choose first, and the buttons in order.
fn viewer_actions() -> Vec<(&'static str, Vec<&'static str>)> {
    use codemason_gui::dialogs::research_table_tab::{EXPORT_CSV, EXTRACT_BUTTON};
    use codemason_gui::dialogs::research_view::{
        BUILD_DECK_LABEL, CONFIRM_UPDATE_LABEL, EXPORT_LABEL, UPDATE_LABEL as UPDATE,
    };
    use codemason_gui::dialogs::research_view_tabs::{ASK_BUTTON, RESEARCH_FURTHER};
    vec![
        ("Report", vec![BUILD_DECK_LABEL]),
        ("Report", vec![UPDATE, CONFIRM_UPDATE_LABEL]),
        ("Report", vec![EXPORT_LABEL, "HTML page"]),
        ("Ask", vec![ASK_BUTTON]),
        ("Ask", vec![RESEARCH_FURTHER]),
        ("Table", vec![EXTRACT_BUTTON]),
        ("Table", vec![EXPORT_CSV]),
    ]
}

/// An item with a report, a source, a recorded question and a saved table, whose
/// texts all name `mark`.
fn item_with_everything(scratch: &Scratch, name: &str, mark: &str) {
    let line = format!("/research create {name} {mark}");
    item_with(scratch, name, "complete", Some(&line));
    let dir = scratch.dir.dir().join("research").join(name);
    std::fs::create_dir_all(dir.join("sources")).expect("sources dir");
    let source = format!(
        "# Web source\n\n- URL: https://site.example/a\n- Title: Source of {mark}\n\n\
         ```text\nText of {mark}.\n```\n"
    );
    std::fs::write(dir.join("sources/web-01.md"), source).expect("source");
    let turn = codemason_app_core::app::research_ask::AskTurn {
        question: format!("What is {mark}?"),
        answer: format!("Answer of {mark}."),
        cited: Vec::new(),
        unknown_citations: Vec::new(),
        covered: true,
        asked_at: chrono::Utc::now(),
    };
    let turn = serde_json::to_string(&turn).expect("turn");
    std::fs::write(dir.join("ASK.jsonl"), format!("{turn}\n")).expect("thread");
    let table = format!(
        r#"{{"columns":[{{"name":"Speed","instruction":"How fast?"}}],"rows":[
            {{"source":1,"title":"Source of {mark}","url":"https://site.example/a",
             "cells":[{{"value":"value of {mark}","quote":"Text","verified":true}}]}}]}}"#
    );
    std::fs::write(dir.join("TABLE.json"), table).expect("table");
}

/// Open the newest report of `topic-a` under `project` in the viewer, on `tab`,
/// and press `buttons` one after the other. A button that is not there is left
/// out: an action that is refused at once asks nothing.
fn press_in_viewer(
    runtime: &tokio::runtime::Runtime,
    harness: &mut Harness<'static, Shell>,
    project: &std::path::Path,
    tab: &str,
    buttons: &[&str],
) {
    use codemason_gui::dialogs::research_view_tabs::ASK_FIELD_LABEL;
    let path = project.join("research/topic-a/RESEARCH-2025-02-14.md");
    let app = harness.state_mut().app_mut();
    app.session.selected_model = None;
    runtime.block_on(app.handle_event(Event::OpenResearchView {
        name: "topic-a".to_string(),
        path,
        markdown: "# topic-a\n\nThe text.\n".to_string(),
    }));
    harness.run_steps(3);
    if tab != "Report" {
        harness.get_by_label(tab).click();
        harness.run_steps(3);
    }
    if tab == "Ask" {
        harness.get_by_label(ASK_FIELD_LABEL).click();
        harness.run_steps(2);
        harness.get_by_label(ASK_FIELD_LABEL).type_text("Why?");
        harness.run_steps(2);
    }
    for button in buttons {
        if let Some(node) = harness.query_by_label(button) {
            node.click();
        }
        harness.run_steps(3);
    }
    let settle = std::time::Duration::from_millis(100);
    runtime.block_on(async { tokio::time::sleep(settle).await });
    harness.run_steps(3);
}

/// The window's project can have an item of the same name as the open one. No
/// button of the viewer works on that item instead: it says that the item is of
/// another project, and both projects stay as they were.
#[test]
fn test_research_view_of_another_project_changes_nothing() {
    let mut wrong = Vec::new();
    for (tab, buttons) in viewer_actions() {
        let there = Scratch::new("view-there");
        let here = Scratch::new("view-here");
        item_with_everything(&there, "topic-a", "there");
        item_with_everything(&here, "topic-a", "here");
        let (runtime, mut harness) = rig(here.dir.dir());
        let before = (tree(here.dir.dir()), tree(there.dir.dir()));
        press_in_viewer(&runtime, &mut harness, there.dir.dir(), tab, &buttons);

        let app = harness.state().app();
        let said = |text: &str| harness.query_all_by_label_contains(text).next().is_some();
        for (holds, what) in [
            (
                app.status == status_text::research_elsewhere("topic-a"),
                "it is refused",
            ),
            (
                said("'topic-a' belongs to another project"),
                "the viewer says so",
            ),
            (app.research_view.is_some(), "the viewer stays open"),
            (app.research_progress.is_empty(), "no run starts"),
            (app.research_ask.error.is_none(), "no question is asked"),
            (app.research_extract.error.is_none(), "no table is made"),
            (
                tree(here.dir.dir()) == before.0,
                "the window's project is as it was",
            ),
            (
                tree(there.dir.dir()) == before.1,
                "the item's project is as it was",
            ),
        ] {
            if !holds {
                wrong.push(format!("{tab} {buttons:?}: not true that {what}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The same buttons go on working in the item's own project.
#[test]
fn test_research_view_acts_in_its_own_project() {
    for (tab, buttons) in viewer_actions() {
        let own = Scratch::new("view-own");
        item_with_everything(&own, "topic-a", "own");
        let (runtime, mut harness) = rig(own.dir.dir());
        let before = tree(own.dir.dir());
        press_in_viewer(&runtime, &mut harness, own.dir.dir(), tab, &buttons);
        let export = own
            .dir
            .dir()
            .join("research/topic-a/export/RESEARCH-2025-02-14.html");
        if buttons.contains(&"HTML page") {
            wait_for_file(&mut harness, &export);
        }
        let app = harness.state().app();
        assert!(
            !app.status.contains(status_text::RESEARCH_ELSEWHERE),
            "{tab} {buttons:?}"
        );
        let acted = !app.research_progress.is_empty()
            || app.research_ask.error.is_some()
            || app.research_extract.error.is_some()
            || tree(own.dir.dir()) != before;
        assert!(acted, "{tab} {buttons:?} did nothing: {}", app.status);
    }
}

/// The other tabs show the open item, not the one of the same name in the
/// window's project.
#[test]
fn test_research_view_reads_the_folder_of_the_open_item() {
    let there = Scratch::new("view-read-there");
    let here = Scratch::new("view-read-here");
    item_with_everything(&there, "topic-a", "there");
    item_with_everything(&here, "topic-a", "here");
    let (runtime, mut harness) = rig(here.dir.dir());
    for (tab, own, other) in [
        ("Sources", "Source of there", "Source of here"),
        ("Ask", "Answer of there.", "Answer of here."),
        ("Table", "value of there", "value of here"),
    ] {
        press_in_viewer(&runtime, &mut harness, there.dir.dir(), "Report", &[]);
        harness.get_by_label(tab).click();
        harness.run_steps(3);
        let shows = |text: &str| harness.query_all_by_label_contains(text).next().is_some();
        assert!(shows(own), "{tab} shows the open item");
        assert!(!shows(other), "{tab} shows nothing of the other item");
    }
}

/// Write item `name` with `lines` more in its frontmatter, and an empty file for
/// each of `files` beside its report.
fn typed_item(scratch: &Scratch, name: &str, status: &str, lines: &str, files: &[(&str, &str)]) {
    let dir = scratch.dir.dir().join("research").join(name);
    std::fs::create_dir_all(&dir).expect("item dir");
    let report = format!(
        "---\nname: {name}\ntitle: About {name}\ntopic: About {name}\nstatus: {status}\n{lines}\
         created: 2026-12-01T09:00:00Z\nmodified: 2026-12-01T09:00:00Z\n---\n\n# {name}\n"
    );
    std::fs::write(dir.join("RESEARCH-2026-12-01.md"), report).expect("report");
    for (file, text) in files {
        std::fs::write(dir.join(file), text).expect("file");
    }
}

/// The frontmatter line of a report that can be run again.
const RECORDED: &str = "invocation: \"/research create a-report topics\"\n";

/// The files of a tracker's second edition.
const SECOND_EDITION: [(&str, &str); 2] = [
    (
        "UPDATE-2026-12-08.md",
        "---\nedition: 2026-12-08\nprevious: 2026-12-01\n\
         counts: 4 added, 2 changed, 1 removed, 3 not confirmed\n---\n\n# News\n",
    ),
    ("SNAPSHOT-2026-12-08.json", "{}"),
];

/// A project with a finished report, a comparison and a tracker.
fn three_types(scratch: &Scratch) {
    typed_item(scratch, "a-report", "complete", RECORDED, &[]);
    typed_item(scratch, "a-comparison", "complete", "type: compare\n", &[]);
    let tracker = "type: track\n";
    typed_item(scratch, "a-tracker", "complete", tracker, &SECOND_EDITION);
}

/// The items among `names` whose row shows.
fn listed<'a>(harness: &Harness<'static, Shell>, names: &[&'a str]) -> Vec<&'a str> {
    let shows = |name: &&&str| {
        let button = format!("{MORE_LABEL} {name}");
        harness.query_by_label(&button).is_some()
    };
    names.iter().filter(shows).copied().collect()
}

const THREE: [&str; 3] = ["a-report", "a-comparison", "a-tracker"];

/// Click what is labelled `label`.
fn press(harness: &mut Harness<'static, Shell>, label: &str) {
    harness.get_by_label(label).click();
    harness.run();
}

/// Open the menu of row `name`.
fn open_menu(harness: &mut Harness<'static, Shell>, name: &str) {
    press(harness, &format!("{MORE_LABEL} {name}"));
}

/// Each row names its type, and a tracker's has the counts of its last edition.
#[test]
fn test_research_list_rows_show_their_type() {
    let scratch = Scratch::new("list-types");
    three_types(&scratch);
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    let in_row = |label: &str, name: &str| {
        let row = harness.get_by_label(&format!("{MORE_LABEL} {name}")).rect();
        harness
            .query_all_by_label(label)
            .any(|node| row.y_range().contains(node.rect().center().y))
    };
    assert!(in_row("Report", "a-report"));
    assert!(in_row("Comparison", "a-comparison"));
    assert!(in_row("Tracker", "a-tracker"));
    assert!(in_row("+4, 2 changed, -1", "a-tracker"));
    assert_eq!(harness.query_all_by_label_contains("changed").count(), 1);
    harness.get_by_label(&format!("{SORT_BY_LABEL} Type"));
    // One line or two, a cell stands in the middle of its row.
    let view = format!("{VIEW_LABEL} a-tracker");
    let middle = harness.get_by_label(&view).rect().center().y;
    let kind = harness.get_by_label("Tracker").rect();
    let counts = harness.get_by_label("+4, 2 changed, -1").rect();
    let status = harness.query_all_by_label("complete");
    let status = status.map(|node| (node.rect().center().y - middle).abs());
    assert!((kind.union(counts).center().y - middle).abs() < 2.0);
    assert!(status.reduce(f32::min).expect("a status") < 1.0);
}

/// The chips keep the items of the chosen types, together with the search, and
/// stay chosen when the list is read again.
#[test]
fn test_type_chips_filter_the_list() {
    let scratch = Scratch::new("list-type-chips");
    three_types(&scratch);
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    assert_eq!(listed(&harness, &THREE), THREE);
    let chosen = |harness: &Harness<'static, Shell>| -> Vec<bool> {
        let toggled = |(_, label): &(_, &str)| {
            let chip = harness.get_by_role_and_label(Role::CheckBox, label);
            chip.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
        };
        list_dialog::TYPE_CHIPS.iter().map(toggled).collect()
    };
    assert_eq!(chosen(&harness), [false, false, false]);

    press(&mut harness, "Trackers");
    assert_eq!(listed(&harness, &THREE), ["a-tracker"]);
    assert_eq!(chosen(&harness), [false, false, true]);

    // With the keyboard, and a second type beside the first.
    harness.get_by_label("Reports").focus();
    harness.run();
    harness.key_press(egui::Key::Space);
    harness.run();
    assert_eq!(listed(&harness, &THREE), ["a-report", "a-tracker"]);
    assert_eq!(chosen(&harness), [true, false, true]);

    harness.get_by_label(SEARCH_LABEL).click();
    harness.run();
    harness.get_by_label(SEARCH_LABEL).type_text("a-rep");
    harness.run();
    assert_eq!(listed(&harness, &THREE), ["a-report"]);

    // Opening it reads the items again.
    press(&mut harness, CLOSE_LIST);
    open_list(&mut harness);
    assert_eq!(listed(&harness, &THREE), ["a-report"]);
    assert_eq!(chosen(&harness), [true, false, true]);
}

/// A list in which the filters leave nothing says so, and its button clears them
/// and leaves the keyboard on the search.
#[test]
fn test_an_empty_filter_says_why_and_can_be_cleared() {
    use codemason_gui::dialogs::research_list::CLEAR_FILTERS_LABEL;
    let scratch = Scratch::new("list-empty-filter");
    typed_item(&scratch, "a-report", "complete", "", &[]);
    typed_item(&scratch, "old-tracker", "archived", "type: track\n", &[]);
    let names = ["a-report", "old-tracker"];
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);

    press(&mut harness, "Comparisons");
    harness.get_by_label("There are no comparisons.");
    assert!(harness.query_by_label(NOTHING_TO_SHOW).is_none());
    press(&mut harness, "Clear filters");
    assert_eq!(CLEAR_FILTERS_LABEL, "Clear filters");
    assert_eq!(listed(&harness, &names), ["a-report"]);
    assert!(harness.get_by_label(SEARCH_LABEL).is_focused());

    press(&mut harness, "Trackers");
    harness.get_by_label(
        "No trackers are shown. 1 archived item matches: turn on Show archived to see it.",
    );
    press(&mut harness, "Comparisons");
    harness.get_by_label(SEARCH_LABEL).click();
    harness.run();
    harness.get_by_label(SEARCH_LABEL).type_text("old");
    harness.run();
    harness.get_by_label(
        "No comparisons or trackers matching \"old\" are shown. 1 archived item matches: turn on \
         Show archived to see it.",
    );
    press(&mut harness, SHOW_ARCHIVED_LABEL);
    assert_eq!(listed(&harness, &names), ["old-tracker"]);
    press(&mut harness, SHOW_ARCHIVED_LABEL);
    press(&mut harness, CLEAR_FILTERS_LABEL);
    assert_eq!(listed(&harness, &names), ["a-report"]);
}

/// With nothing but archived items there is no filter to clear: the message names the
/// chip that shows them. Clearing filters leaves that chip as it is.
#[test]
fn test_a_list_of_archived_items_says_so() {
    use codemason_gui::dialogs::research_list::CLEAR_FILTERS_LABEL;
    let scratch = Scratch::new("list-all-archived");
    typed_item(&scratch, "old", "archived", "", &[]);
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    harness.get_by_label("Every item is archived. Turn on Show archived to see them.");
    assert!(harness.query_by_label(CLEAR_FILTERS_LABEL).is_none());
    press(&mut harness, SHOW_ARCHIVED_LABEL);
    assert_eq!(listed(&harness, &["old"]), ["old"]);
    press(&mut harness, "Trackers");
    press(&mut harness, CLEAR_FILTERS_LABEL);
    assert_eq!(listed(&harness, &["old"]), ["old"]);
}

/// Only a finished report that no run is working on can become a tracker. The file
/// of an item that is being updated still says `complete`.
#[test]
fn test_track_changes_is_offered_on_reports_only() {
    use codemason_app_core::research_progress::ResearchProgress;
    use codemason_gui::dialogs::research_list::TRACK_LABEL;
    let scratch = Scratch::new("list-track-offer");
    three_types(&scratch);
    typed_item(&scratch, "busy-report", "complete", RECORDED, &[]);
    typed_item(&scratch, "stopped-report", "in-progress", RECORDED, &[]);
    typed_item(&scratch, "draft-report", "draft", RECORDED, &[]);
    typed_item(&scratch, "old-report", "archived", RECORDED, &[]);
    let rivals = "invocation: \"/research create rivals rivals --mode competitive\"\n";
    typed_item(&scratch, "rivals", "complete", rivals, &[]);
    let deck = scratch.dir.dir().join("research/only-a-deck");
    std::fs::create_dir_all(&deck).expect("deck dir");
    std::fs::write(deck.join("DECK-2026-12-01.md"), "# Slides\n").expect("deck");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    let app = harness.state_mut().app_mut();
    app.begin_research_progress(ResearchProgress::new("busy-report", "topics"));
    open_list(&mut harness);
    press(&mut harness, SHOW_ARCHIVED_LABEL);
    let mut offered = Vec::new();
    for name in [
        "a-report",
        "a-comparison",
        "a-tracker",
        "busy-report",
        "stopped-report",
        "draft-report",
        "old-report",
        "rivals",
        "only-a-deck",
    ] {
        open_menu(&mut harness, name);
        assert!(harness.query_by_label("Copy path").is_some(), "{name}");
        if harness.query_by_label(TRACK_LABEL).is_some() {
            offered.push(name);
        }
        // Esc closes the menu, and can close the list with it.
        harness.key_press(egui::Key::Escape);
        harness.run();
        if !list_open(&harness.ctx) {
            open_list(&mut harness);
        }
    }
    assert_eq!(offered, ["a-report", "rivals"]);
}

/// Track changes says what it does, and then runs the update with the new type.
#[test]
fn test_track_changes_asks_and_then_runs_the_update_as_a_tracker() {
    use codemason_gui::dialogs::research_list::{BACK_LABEL, TRACK_LABEL};
    let scratch = Scratch::new("list-track-run");
    three_types(&scratch);
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    // It ends where a tracker asks for a model, so nothing is searched.
    harness.state_mut().app_mut().session.agent_info.model = None;
    let mut bus = harness.state().app().event_bus.subscribe();
    let cards = |harness: &Harness<'static, Shell>| harness.state().app().research_progress.len();
    open_list(&mut harness);
    open_menu(&mut harness, "a-report");
    press(&mut harness, TRACK_LABEL);
    for said in [
        "Turn the report a-report into a tracker?",
        "you check what to watch",
        "The report is kept",
        "cannot be turned back into a report",
    ] {
        harness.get_by_label_contains(said);
    }
    press(&mut harness, BACK_LABEL);
    assert_eq!(cards(&harness), 0, "Back runs nothing");

    open_menu(&mut harness, "a-report");
    press(&mut harness, TRACK_LABEL);
    press(&mut harness, CONFIRM_LABEL);
    assert!(!list_open(&harness.ctx), "the run's card is in view");
    let card = harness.state().app().research_progress.last().cloned();
    let card = card.expect("the run has a card");
    assert_eq!(
        card.invocation.as_deref(),
        Some("/research update a-report --type track")
    );
    assert_eq!(
        card.kind,
        codemason_app_core::app::research_menu::ResearchKind::Track
    );
    let event = wait_for(
        &mut bus,
        |event| matches!(event, Event::AgentNotice { message, .. } if message.contains("a-report failed:")),
    );
    let Event::AgentNotice { message, .. } = event else {
        unreachable!("the waiter matched an agent notice, not {event:?}");
    };
    assert!(message.contains("needs a model"), "{message}");
}

/// A report without a recorded command cannot become a tracker, and one of a
/// project that is no longer the window's is left alone.
#[test]
fn test_track_changes_starts_nothing_that_cannot_run() {
    use codemason_gui::dialogs::research_list::{BACK_LABEL, TRACK_LABEL};
    let scratch = Scratch::new("list-track-refused");
    let other = Scratch::new("list-track-other");
    typed_item(&scratch, "unrecorded", "complete", "", &[]);
    typed_item(&scratch, "a-report", "complete", RECORDED, &[]);
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    open_menu(&mut harness, "unrecorded");
    press(&mut harness, TRACK_LABEL);
    harness.get_by_label_contains("Create a tracker under a new name instead");
    assert!(
        harness
            .get_by_label(CONFIRM_LABEL)
            .accesskit_node()
            .is_disabled()
    );
    press(&mut harness, BACK_LABEL);

    open_menu(&mut harness, "a-report");
    press(&mut harness, TRACK_LABEL);
    harness.state_mut().app_mut().cwd_path = other.dir.dir().to_path_buf();
    press(&mut harness, CONFIRM_LABEL);
    let app = harness.state().app();
    assert!(app.research_progress.is_empty());
    assert_eq!(app.status, status_text::research_elsewhere("a-report"));
}

/// At the smallest window a row still has its name, title, type, counts and
/// buttons, without scrolling sideways.
#[test]
fn test_research_list_keeps_its_types_in_the_smallest_window() {
    let scratch = Scratch::new("list-types-smallest");
    three_types(&scratch);
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    harness.set_size(egui::vec2(640.0, 420.0));
    harness.run();
    open_list(&mut harness);
    press(&mut harness, "Trackers");
    let dialog = harness
        .get_by_role_and_label(Role::Dialog, RESEARCH_LIST_TITLE)
        .rect();
    for label in [
        "Reports",
        "Comparisons",
        "Trackers",
        SHOW_ARCHIVED_LABEL,
        "a-tracker",
        "About a-tracker",
        "Tracker",
        "+4, 2 changed, -1",
        "2026-12-01",
        &format!("{MORE_LABEL} a-tracker"),
    ] {
        let rect = harness.get_by_label(label).rect();
        assert!(
            dialog.contains_rect(rect),
            "{label}: {rect:?} in {dialog:?}"
        );
    }
}

/// A row's menu is inside the smallest window, and its last entry can be reached.
#[test]
fn test_a_row_menu_fits_the_smallest_window() {
    let scratch = Scratch::new("list-menu-smallest");
    three_types(&scratch);
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    harness.set_size(egui::vec2(640.0, 420.0));
    harness.run();
    open_list(&mut harness);
    open_menu(&mut harness, "a-report");
    for label in [DELETE_LABEL, "Open folder"] {
        harness.get_by_label(label).scroll_to_me();
        harness.run();
        let entry = harness.get_by_label(label).rect();
        let window = harness.ctx.content_rect();
        assert!(window.contains_rect(entry), "{label}: {entry:?}");
        assert!(entry.width() < 300.0, "{label}: {entry:?}");
    }
    harness.get_by_label(DELETE_LABEL).scroll_to_me();
    harness.run();
    press(&mut harness, DELETE_LABEL);
    harness.get_by_label_contains("This cannot be undone");
}

/// What a tracker finds are changes, not only findings.
#[test]
fn test_the_schedule_form_speaks_of_changes() {
    use codemason_gui::dialogs::research_list::SCHEDULE_LABEL;
    let scratch = Scratch::new("list-schedule-words");
    three_types(&scratch);
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    open_menu(&mut harness, "a-tracker");
    press(&mut harness, SCHEDULE_LABEL);
    harness.get_by_role_and_label(Role::CheckBox, "Only notify when something changes");
}

/// Press Tab, or Shift+Tab when `back`, until what is labelled `label` has the
/// focus. After each press the focused one of `among` is wholly in view.
fn tab_to(harness: &mut Harness<'static, Shell>, label: &str, back: bool, among: &[&str]) {
    let modifiers = if back {
        egui::Modifiers::SHIFT
    } else {
        egui::Modifiers::NONE
    };
    for _ in 0..90 {
        harness.key_press_modifiers(modifiers, egui::Key::Tab);
        harness.run();
        let focused = among
            .iter()
            .find(|name| harness.query_all_by_label(name).any(|n| n.is_focused()));
        if let Some(name) = focused {
            let id = harness.ctx.memory(egui::Memory::focused).expect("a focus");
            let drawn = harness.ctx.read_response(id).expect("it is drawn");
            assert!(
                drawn.interact_rect.contains_rect(drawn.rect.shrink(1.0)),
                "{name}: {:?} of {:?} is in view",
                drawn.interact_rect,
                drawn.rect
            );
            if *name == label {
                return;
            }
        }
    }
    panic!("Tab did not reach {label}");
}

/// In the smallest window the menu scrolls to the entry that the keyboard is on.
#[test]
fn test_the_row_menu_follows_the_keyboard_in_the_smallest_window() {
    use codemason_gui::dialogs::research_list::TRACK_LABEL;
    const ENTRIES: [&str; 6] = [
        "Open folder",
        "Copy path",
        UPDATE_LABEL,
        TRACK_LABEL,
        ARCHIVE_LABEL,
        DELETE_LABEL,
    ];
    let scratch = Scratch::new("list-menu-keyboard");
    three_types(&scratch);
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    harness.set_size(egui::vec2(640.0, 420.0));
    harness.run();
    open_list(&mut harness);
    open_menu(&mut harness, "a-report");
    for label in ENTRIES {
        tab_to(&mut harness, label, false, &ENTRIES);
    }
    for label in ENTRIES.iter().rev().skip(1) {
        tab_to(&mut harness, label, true, &ENTRIES);
    }
    tab_to(&mut harness, TRACK_LABEL, false, &ENTRIES);
    harness.key_press(egui::Key::Enter);
    harness.run();
    harness.get_by_label_contains("Turn the report a-report into a tracker?");
}

/// Two reports that have `tags`.
fn tagged(scratch: &Scratch, tags: &[String]) {
    let line = format!("tags: \"{}\"\n", tags.join(", "));
    let line = if tags.is_empty() { "" } else { &line };
    typed_item(scratch, "a-report", "complete", line, &[]);
    typed_item(scratch, "b-report", "complete", "", &[]);
}

/// However many tags there are, two rows stay in the smallest window, and each tag's
/// chip can be reached with the keyboard.
#[test]
fn test_tags_leave_the_rows_their_room_in_the_smallest_window() {
    let rows = |tags: &[String]| {
        let scratch = Scratch::new("list-many-tags");
        tagged(&scratch, tags);
        let (_runtime, mut harness) = rig(scratch.dir.dir());
        harness.set_size(egui::vec2(640.0, 420.0));
        harness.run();
        open_list(&mut harness);
        let place = |harness: &Harness<'static, Shell>| {
            ["a-report", "b-report"].map(|name| {
                let button = format!("{MORE_LABEL} {name}");
                harness.get_by_label(&button).rect()
            })
        };
        let places = place(&harness);
        if let (Some(first), Some(last)) = (tags.first(), tags.last()) {
            let among: Vec<&str> = tags.iter().map(String::as_str).collect();
            tab_to(&mut harness, last, false, &among);
            harness.key_press(egui::Key::Space);
            harness.run();
            assert_eq!(listed(&harness, &["a-report", "b-report"]), ["a-report"]);
            // Its check mark makes it wider, and it is still wholly in view.
            let chip = harness.ctx.memory(egui::Memory::focused).expect("a focus");
            let chip = harness.ctx.read_response(chip).expect("it is drawn");
            assert!(chip.interact_rect.contains_rect(chip.rect.shrink(1.0)));
            tab_to(&mut harness, first, true, &among);
            harness.key_press(egui::Key::Space);
            harness.run();
        }
        places
    };
    let plain = rows(&[]);
    let few: Vec<String> = (10..20).map(|n| format!("tag-{n}")).collect();
    let many: Vec<String> = (10..50).map(|n| format!("tag-{n}")).collect();
    let long: Vec<String> = (10..20)
        .map(|n| format!("tag-{n}-{}", "long".repeat(60)))
        .collect();
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 420.0));
    assert!(plain.iter().all(|row| window.contains_rect(*row)));
    for tags in [few, many, long] {
        assert_eq!(rows(&tags), plain, "{} tags", tags.len());
    }
}

/// A tag is shown as plain text in a chip of limited width, and still finds the
/// items that have it.
#[test]
fn test_a_tag_is_plain_text_and_still_filters() {
    let scratch = Scratch::new("list-odd-tags");
    let long = "x".repeat(300);
    tagged(&scratch, &["in\u{202e}voice".to_string(), long.clone()]);
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    let width = harness.get_by_label(&long).rect().width();
    assert!(width <= 200.0, "{width}");
    press(&mut harness, "invoice");
    assert_eq!(listed(&harness, &["a-report", "b-report"]), ["a-report"]);
    // Nothing is left, and the message names the tag as plain text too.
    press(&mut harness, "Trackers");
    harness.get_by_label("There are no trackers with the tag \"invoice\".");
}

/// An item that a scheduled update holds is running, though it has no card.
#[test]
fn test_a_scheduled_update_shows_as_running() {
    use codemason_gui::dialogs::research_list::TRACK_LABEL;
    let scratch = Scratch::new("list-scheduled-run");
    typed_item(&scratch, "a-report", "complete", RECORDED, &[]);
    let root = scratch.dir.dir().join("research");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    let held = codemason_research::run_claim::ItemRunClaim::try_claim(&root, "a-report");
    let _held = held.expect("claim");
    open_list(&mut harness);
    // The pass that looks for it runs with the housekeeping.
    harness
        .state_mut()
        .app_mut()
        .rescan_research_list_after_runs();
    harness.run_steps(2);
    harness.get_by_label("running");
    harness
        .get_by_label(&format!("{MORE_LABEL} a-report"))
        .click();
    harness.run_steps(3);
    assert!(harness.query_by_label("Copy path").is_some());
    assert!(harness.query_by_label(TRACK_LABEL).is_none());
}

/// The rows know the project they were read from, so a window that has moved on
/// before the question was asked starts nothing either.
#[test]
fn test_track_changes_belongs_to_the_project_of_its_row() {
    use codemason_gui::dialogs::research_list::TRACK_LABEL;
    let scratch = Scratch::new("list-track-moved");
    let other = Scratch::new("list-track-moved-to");
    typed_item(&scratch, "a-report", "complete", RECORDED, &[]);
    typed_item(&other, "a-report", "complete", RECORDED, &[]);
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    harness.state_mut().app_mut().cwd_path = other.dir.dir().to_path_buf();
    open_menu(&mut harness, "a-report");
    press(&mut harness, TRACK_LABEL);
    press(&mut harness, CONFIRM_LABEL);
    let app = harness.state().app();
    assert!(app.research_progress.is_empty());
    assert_eq!(app.status, status_text::research_elsewhere("a-report"));
}

/// A narrow table has no Name column, so it is not sorted by it. The choice is
/// there again when the column is.
#[test]
fn test_a_narrow_table_is_sorted_by_a_column_it_has() {
    let scratch = Scratch::new("list-narrow-sort");
    typed_item(&scratch, "a-first", "complete", "", &[]);
    typed_item(&scratch, "z-newest", "complete", "", &[]);
    let newest = scratch
        .dir
        .dir()
        .join("research/z-newest/RESEARCH-2026-12-01.md");
    let text = std::fs::read_to_string(&newest).expect("report");
    let text = text.replace("modified: 2026-12-01", "modified: 2026-12-09");
    std::fs::write(&newest, text).expect("report");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    press(&mut harness, &format!("{SORT_BY_LABEL} Name"));
    let first = |harness: &Harness<'static, Shell>| {
        let top = |name| {
            let button = format!("{MORE_LABEL} {name}");
            harness.get_by_label(&button).rect().top()
        };
        if top("a-first") < top("z-newest") {
            "a-first"
        } else {
            "z-newest"
        }
    };
    assert_eq!(first(&harness), "a-first");
    harness.set_size(egui::vec2(640.0, 420.0));
    harness.run();
    assert_eq!(first(&harness), "z-newest");
    harness.set_size(egui::vec2(1400.0, 900.0));
    harness.run();
    assert_eq!(first(&harness), "a-first");
}

/// A tag can be a whole sentence. The message of an empty list has the start of it.
#[test]
fn test_a_long_tag_is_cut_in_the_message_of_an_empty_list() {
    let scratch = Scratch::new("list-long-tag-message");
    let long = "x".repeat(300);
    tagged(&scratch, std::slice::from_ref(&long));
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_list(&mut harness);
    press(&mut harness, &long);
    press(&mut harness, "Trackers");
    let cut = "x".repeat(60);
    harness.get_by_label(&format!("There are no trackers with the tag \"{cut}...\"."));
}

/// Nothing is looked up for a List that is closed.
#[test]
fn test_a_closed_list_does_not_look_for_running_items() {
    let scratch = Scratch::new("list-closed-claims");
    typed_item(&scratch, "a-report", "complete", RECORDED, &[]);
    let root = scratch.dir.dir().join("research");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    let held = codemason_research::run_claim::ItemRunClaim::try_claim(&root, "a-report");
    let _held = held.expect("claim");
    let claimed = |harness: &mut Harness<'static, Shell>| {
        let app = harness.state_mut().app_mut();
        app.rescan_research_list_after_runs();
        app.research_claimed().to_vec()
    };
    open_list(&mut harness);
    assert_eq!(claimed(&mut harness), ["a-report"]);
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert_eq!(claimed(&mut harness), Vec::<String>::new());
    // It is found again with the List.
    open_list(&mut harness);
    assert_eq!(claimed(&mut harness), ["a-report"]);
}

/// Three reports and the collections `names`, of which the last has two of them.
fn collected(scratch: &Scratch, names: &[String]) {
    use codemason_research::collection::{Collection, save};
    typed_item(scratch, "a-report", "complete", "", &[]);
    let line = names.last().map(|name| format!("collection: {name}\n"));
    let line = line.unwrap_or_default();
    typed_item(scratch, "b-report", "complete", &line, &[]);
    typed_item(scratch, "c-report", "complete", &line, &[]);
    for name in names {
        let name = name.clone();
        let collection = Collection {
            name,
            ..Collection::default()
        };
        save(&scratch.dir.dir().join("research"), &collection).expect("collection");
    }
}

/// However many collections there are, two rows stay in the smallest window, and
/// each collection's chip can be reached with the keyboard.
#[test]
fn test_collections_leave_the_rows_their_room_in_the_smallest_window() {
    use codemason_gui::dialogs::research_collections::{
        ALL_RESEARCH, EDIT_COLLECTION, EDITOR_BACK, NEW_COLLECTION,
    };
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 420.0));
    let two_rows = |harness: &Harness<'static, Shell>, names: [&str; 2]| {
        let places = names.map(|name| {
            let button = format!("{MORE_LABEL} {name}");
            harness.get_by_label(&button).rect()
        });
        assert!(
            places.iter().all(|row| window.contains_rect(*row)),
            "{names:?}: {places:?}"
        );
        places
    };
    let mut plain = None;
    for count in [0, 10, 40] {
        let names: Vec<String> = (10..10 + count).map(|n| format!("group-{n}")).collect();
        let scratch = Scratch::new("list-many-collections");
        collected(&scratch, &names);
        let (_runtime, mut harness) = rig(scratch.dir.dir());
        harness.set_size(window.size());
        harness.run();
        open_list(&mut harness);
        let places = two_rows(&harness, ["a-report", "b-report"]);
        assert_eq!(*plain.get_or_insert(places), places, "{count} collections");
        let Some(last) = names.last() else {
            continue;
        };
        let all = format!("{ALL_RESEARCH} (3)");
        let mut chips = vec![all.clone()];
        chips.extend(names.iter().map(|name| {
            let items = if name == last { 2 } else { 0 };
            format!("{name} ({items})")
        }));
        chips.extend([EDIT_COLLECTION, NEW_COLLECTION].map(String::from));
        let among: Vec<&str> = chips.iter().map(String::as_str).collect();
        let last = format!("{last} (2)");
        tab_to(&mut harness, &last, false, &among);
        harness.key_press(egui::Key::Space);
        harness.run();
        let every = ["a-report", "b-report", "c-report"];
        assert_eq!(listed(&harness, &every), ["b-report", "c-report"]);
        two_rows(&harness, ["b-report", "c-report"]);
        // Its check mark makes it wider, and it is still wholly in view.
        let chip = harness.ctx.memory(egui::Memory::focused).expect("a focus");
        let chip = harness.ctx.read_response(chip).expect("it is drawn");
        assert!(chip.interact_rect.contains_rect(chip.rect.shrink(1.0)));
        // Edit is beside the chosen one, and the first is reached again.
        tab_to(&mut harness, EDIT_COLLECTION, false, &among);
        tab_to(&mut harness, &all, true, &among);
        tab_to(&mut harness, EDIT_COLLECTION, false, &among);
        harness.key_press(egui::Key::Enter);
        harness.run();
        harness.get_by_label(EDITOR_BACK);
    }
}

/// A collection's name can be longer than the window. Its chip is cut, and keeps
/// the whole name for a screen reader.
#[test]
fn test_a_long_collection_name_is_cut_in_its_chip() {
    let scratch = Scratch::new("list-long-collection");
    let long = format!("group-{}", "long".repeat(14));
    collected(&scratch, std::slice::from_ref(&long));
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    harness.set_size(egui::vec2(640.0, 420.0));
    harness.run();
    open_list(&mut harness);
    let chip = harness.get_by_label(&format!("{long} (2)")).rect();
    assert!(chip.width() <= 200.0, "{chip:?}");
}

/// Tab goes from row to row, also to those that were out of view, and each is
/// brought into view. Shift+Tab goes back.
#[test]
fn test_tab_reaches_every_row_in_the_smallest_window() {
    let scratch = Scratch::new("list-tab-rows");
    let names: Vec<String> = (10..30).map(|n| format!("item-{n}")).collect();
    for name in &names {
        typed_item(&scratch, name, "complete", "", &[]);
    }
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    harness.set_size(egui::vec2(640.0, 420.0));
    harness.run();
    open_list(&mut harness);
    press(&mut harness, "Sort by Title");
    let buttons: Vec<String> = names
        .iter()
        .flat_map(|name| {
            [
                format!("{VIEW_LABEL} {name}"),
                format!("{MORE_LABEL} {name}"),
            ]
        })
        .collect();
    let among: Vec<&str> = buttons.iter().map(String::as_str).collect();
    // Each button is met in turn: none is skipped.
    for label in &among {
        tab_to(&mut harness, label, false, &[label]);
    }
    let (first, last) = (among[0], among[among.len() - 1]);
    assert!(harness.query_by_label(first).is_none(), "it has scrolled");
    for label in among.iter().rev().skip(1) {
        harness.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Tab);
        harness.run();
        assert!(harness.get_by_label(label).is_focused(), "back to {label}");
    }
    assert!(harness.query_by_label(last).is_none(), "it has scrolled");
}

/// The Table tab's sources are reached the same way.
#[test]
fn test_tab_reaches_every_source_of_the_table_tab() {
    let scratch = Scratch::new("view-table-tab-keys");
    let (runtime, mut harness) = rig(scratch.dir.dir());
    write_sources(&scratch, "table-run");
    let rows: Vec<String> = (10..40)
        .map(|n| {
            format!(
                r#"{{"source":{n},"title":"Page {n}","url":"https://a.example/{n}",
                 "cells":[{{"value":"v{n}","quote":"","verified":true}}]}}"#
            )
        })
        .collect();
    let table = format!(
        r#"{{"columns":[{{"name":"Speed","instruction":"How fast?"}}],"rows":[{}]}}"#,
        rows.join(",")
    );
    let file = scratch.dir.dir().join("research/table-run/TABLE.json");
    std::fs::write(file, table).expect("table");
    open_long_report(&scratch, &runtime, &mut harness, "table-run");
    harness.set_size(egui::vec2(640.0, 480.0));
    harness.run();
    press(&mut harness, "Table");
    let labels: Vec<String> = (10..40).map(|n| format!("[#{n}] Page {n}")).collect();
    for label in &labels {
        tab_to(&mut harness, label, false, &[label]);
    }
    for label in labels.iter().rev().skip(1) {
        harness.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Tab);
        harness.run();
        assert!(harness.get_by_label(label).is_focused(), "back to {label}");
    }
}

/// The agent and prompt of the stored agent job `job`.
fn agent_and_prompt(job: &codemason_types::AppJob) -> (&str, &str) {
    match &job.work {
        codemason_types::JobWork::Agent { agent, prompt } => (agent, prompt),
        codemason_types::JobWork::Workflow(_) => panic!("a workflow job"),
    }
}
