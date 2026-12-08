//! Tests for the Spec menu: the ribbon's Spec tab before Help, its three
//! entries (Create, List, Implement), and the two dialogs they open.
//!
//! Create's dialog is the `/spec create` option list (Name, Requirement, then
//! the optional From research and Target folder, both dropdowns over what the
//! window can see), and its Ok hands the values to
//! `App::spec_create_from_menu`. Implement's picker lists the specs under
//! the focused session's `specs/` root and hands the chosen ID to
//! `App::spec_impl_from_menu`. List reports the specs in the message window.
//!
//! The specs are written into a `target/temp` scratch tree (never the
//! repository), and the App's working directory points at it, so each test owns
//! every spec it asserts on.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::log_channel::tui_log_channel;
use codemason_gui::Shell;
use codemason_gui::dialogs::spec_create::{
    CANCEL_CREATE, FOLDER_LABEL, FROM_RESEARCH_LABEL, NAME_LABEL, NO_RESEARCH, OK_CREATE,
    REQUIREMENT_LABEL, SPEC_CREATE_TITLE, THIS_PROJECT, is_open as create_open,
};
use codemason_gui::dialogs::spec_implement::{
    CANCEL_IMPLEMENT, OK_IMPLEMENT, SPEC_IMPLEMENT_TITLE, is_open as implement_open,
};
use codemason_gui::keys::default_keymap;
use codemason_gui::platform::menu::MenuAction;
use codemason_gui::ribbon::{RibbonAction, TABS};
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A scratch project directory with the specs a test writes.
///
/// The directory and its removal on drop are [`support::Scratch`]'s; only the
/// spec layout is this test's own.
struct Scratch {
    dir: support::Scratch,
}

impl Scratch {
    /// An empty project directory, with a `specs/` root only when a test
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

    /// Write `specs/<id>/SPEC.md` with a title and a frontmatter status.
    ///
    /// # Arguments
    ///
    /// * `id` - the spec identifier (its directory name).
    /// * `title` - the spec's H1.
    /// * `status` - the `status:` frontmatter value.
    fn spec(&self, id: &str, title: &str, status: &str) -> &Self {
        let spec_dir = self.dir.dir().join("specs").join(id);
        std::fs::create_dir_all(&spec_dir).expect("spec dir");
        std::fs::write(
            spec_dir.join("SPEC.md"),
            format!("---\nstatus: {status}\n---\n\n# {title}\n"),
        )
        .expect("SPEC.md");
        self
    }

    /// Give `id` a `PLAN.md` holding one pending task, so `/spec impl` has
    /// something to run.
    ///
    /// # Arguments
    ///
    /// * `id` - the spec identifier.
    fn plan(&self, id: &str) -> &Self {
        std::fs::write(
            self.dir.dir().join("specs").join(id).join("PLAN.md"),
            "## Tasks\n\n\
             | ID | Title | Requirement | Effort | Priority | Status | Dependencies |\n\
             |---|---|---|---|---|---|---|\n\
             | T-001 | Add the thing | FR-001 | S | Critical | pending | - |\n",
        )
        .expect("PLAN.md");
        self
    }

    /// Write `research/<name>/RESEARCH-<stamp>.md`, so the Create dialog's
    /// **From research** dropdown offers it.
    ///
    /// # Arguments
    ///
    /// * `name` - the research item name (its directory name).
    fn research(&self, name: &str) -> &Self {
        let dir = self.dir.dir().join("research").join(name);
        std::fs::create_dir_all(&dir).expect("research item dir");
        std::fs::write(
            dir.join("RESEARCH-2025-02-14.md"),
            format!("---\nname: {name}\ntitle: {name}\n---\n\n# {name}\n"),
        )
        .expect("RESEARCH-2025-02-14.md");
        self
    }
}

/// A running window whose App works in `dir`, on the Spec tab.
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
    let (_logs_tx, logs) = tui_log_channel(64);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    harness.run();
    harness.get_by_label("Spec").click();
    harness.run();
    (runtime, harness)
}

/// Open the Spec tab's entry labelled `entry`.
fn open_entry(harness: &mut Harness<'static, Shell>, entry: &str) {
    harness.get_by_label("Spec").click();
    harness.run();
    harness.get_by_label(entry).click();
    harness.run();
}

/// Every label on the ribbon's Spec tab, in order.
fn spec_tab_labels() -> Vec<&'static str> {
    let tab = TABS.iter().find(|t| t.label == "Spec").expect("Spec tab");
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

#[test]
fn test_spec_tab_sits_before_help_with_create_list_and_implement() {
    let labels: Vec<&str> = TABS.iter().map(|t| t.label).collect();
    let spec = labels.iter().position(|l| *l == "Spec").expect("Spec tab");
    let help = labels.iter().position(|l| *l == "Help").expect("Help tab");
    // Spec is the last of the work tabs before Help, with the Research tab
    // between them (`test_research_menu_gui` pins that pair).
    assert!(spec < help, "Spec sits before Help: {labels:?}");
    assert_eq!(
        spec + 2,
        help,
        "Spec sits two tabs before Help, with Research between them: {labels:?}"
    );
    assert_eq!(spec_tab_labels(), ["Create", "List", "Implement"]);
}

#[test]
fn test_spec_tab_entries_are_the_spec_menus_own_actions() {
    let tab = TABS.iter().find(|t| t.label == "Spec").expect("Spec tab");
    let actions: Vec<RibbonAction> = tab
        .groups
        .iter()
        .flat_map(|g| g.items.iter().map(|i| i.action))
        .collect();
    assert_eq!(
        actions,
        [
            RibbonAction::Menu(MenuAction::SpecCreate),
            RibbonAction::Menu(MenuAction::SpecList),
            RibbonAction::Menu(MenuAction::SpecImplement),
        ]
    );
}

#[test]
fn test_spec_create_opens_with_name_then_requirement() {
    let scratch = Scratch::new("create-opens");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    assert!(create_open(&harness.ctx));
    assert!(
        harness
            .query_all_by_label(SPEC_CREATE_TITLE)
            .next()
            .is_some()
    );
    assert!(harness.get_by_label(NAME_LABEL).is_focused());
    // The optional options `/spec create` documents are offered too.
    for label in [REQUIREMENT_LABEL, FROM_RESEARCH_LABEL, FOLDER_LABEL] {
        assert!(
            harness.query_all_by_label(label).next().is_some(),
            "{label} is missing"
        );
    }
}

#[test]
fn test_spec_create_ok_stays_disabled_until_the_name_is_a_spec_id() {
    let scratch = Scratch::new("create-ready");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    // A blank dialog cannot create anything.
    assert!(
        harness
            .get_by_label(OK_CREATE)
            .accesskit_node()
            .is_disabled(),
        "Create starts disabled"
    );
    harness.get_by_label(NAME_LABEL).type_text("has space");
    harness.run();
    // "has space" is not a spec ID, so Create stays disabled.
    assert!(
        harness
            .get_by_label(OK_CREATE)
            .accesskit_node()
            .is_disabled(),
        "an invalid spec ID keeps Create disabled"
    );
}

#[test]
fn test_spec_create_ok_stays_disabled_until_the_requirement_is_filled() {
    let scratch = Scratch::new("create-requirement");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    harness.get_by_label(NAME_LABEL).type_text("websocket");
    harness.run();
    assert!(
        harness
            .get_by_label(OK_CREATE)
            .accesskit_node()
            .is_disabled(),
        "a blank requirement keeps Create disabled"
    );
}

#[test]
fn test_spec_create_offers_the_optional_options_as_dropdowns_on_nothing() {
    let scratch = Scratch::new("create-dropdowns");
    scratch.research("realtime-collab");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    // Both optional options are choices out of what the window can see, so
    // they are dropdowns rather than fields that take typed text, and each
    // starts on the entry that leaves the option out.
    let research = harness.get_by_role_and_label(Role::ComboBox, FROM_RESEARCH_LABEL);
    assert_eq!(research.value().as_deref(), Some(NO_RESEARCH));
    let folder = harness.get_by_role_and_label(Role::ComboBox, FOLDER_LABEL);
    assert_eq!(folder.value().as_deref(), Some(THIS_PROJECT));
    // The project's research item is offered, not typed in.
    research.click();
    harness.run();
    harness.get_by_role_and_label(Role::MenuItem, "realtime-collab");
}

#[test]
fn test_spec_create_links_the_research_item_chosen_from_its_dropdown() {
    let scratch = Scratch::new("create-research-dropdown");
    scratch.research("realtime-collab");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    harness.get_by_label(NAME_LABEL).type_text("websocket");
    harness.run();
    harness.get_by_label(REQUIREMENT_LABEL).click();
    harness.run();
    harness
        .get_by_label(REQUIREMENT_LABEL)
        .type_text("real-time collaboration");
    harness.run();
    harness
        .get_by_role_and_label(Role::ComboBox, FROM_RESEARCH_LABEL)
        .click();
    harness.run();
    harness
        .get_by_role_and_label(Role::MenuItem, "realtime-collab")
        .click();
    harness.run();
    harness.get_by_label(OK_CREATE).click();
    harness.run();
    assert!(!create_open(&harness.ctx));
    // The chosen item reached the backend: the spec is generated with the
    // link the dropdown offered.
    let text = transcript_text(harness.state().app());
    assert!(text.contains("realtime-collab"), "{text}");
}

#[test]
fn test_spec_create_targets_the_project_chosen_from_its_dropdown() {
    let scratch = Scratch::new("create-folder-dropdown");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    // A second project the window knows about, which the dropdown offers by
    // name and hands over as its root.
    let other = scratch.dir.dir().join("other-project");
    std::fs::create_dir_all(&other).expect("other project directory");
    let project = harness
        .state()
        .app()
        .storage
        .ensure_project(&other.to_string_lossy())
        .expect("the second project");
    open_entry(&mut harness, "Create");
    harness.get_by_label(NAME_LABEL).type_text("websocket");
    harness.run();
    harness.get_by_label(REQUIREMENT_LABEL).click();
    harness.run();
    harness
        .get_by_label(REQUIREMENT_LABEL)
        .type_text("real-time collaboration");
    harness.run();
    // The entries read as project names, so the reader picks a project, not a
    // path; the value handed over is that project's root.
    harness
        .get_by_role_and_label(Role::ComboBox, FOLDER_LABEL)
        .click();
    harness.run();
    harness
        .get_by_role_and_label(Role::MenuItem, &project.name)
        .click();
    harness.run();
    assert_eq!(
        harness
            .get_by_role_and_label(Role::ComboBox, FOLDER_LABEL)
            .value()
            .as_deref(),
        Some(project.name.as_str()),
        "the box shows the project it will write into"
    );
    harness.get_by_label(OK_CREATE).click();
    harness.run();
    assert!(!create_open(&harness.ctx));
    let text = transcript_text(harness.state().app());
    assert!(
        text.contains(&project.worktree),
        "the target reached the backend as the project's root: {text}"
    );
}

#[test]
fn test_spec_create_tells_two_projects_with_one_name_apart() {
    let scratch = Scratch::new("create-folder-same-name");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    // A project is named after the last component of its path, so these two are
    // both `app`. A dropdown offering two rows reading `app` would leave the
    // reader unable to say which checkout receives the spec.
    let client = scratch.dir.dir().join("client").join("app");
    let server = scratch.dir.dir().join("server").join("app");
    let mut rows = Vec::new();
    for dir in [&client, &server] {
        std::fs::create_dir_all(dir).expect("project directory");
        rows.push(
            harness
                .state()
                .app()
                .storage
                .ensure_project(&dir.to_string_lossy())
                .expect("the project"),
        );
    }
    assert_eq!(rows[0].name, "app");
    assert_eq!(
        rows[1].name, "app",
        "the premise: storage derives both names from the last path component"
    );
    open_entry(&mut harness, "Create");
    // Name and requirement first, while the dialog's own focus reaches them;
    // the dropdown then chooses which of the two checkouts is written into.
    harness.get_by_label(NAME_LABEL).type_text("websocket");
    harness.run();
    harness.get_by_label(REQUIREMENT_LABEL).click();
    harness.run();
    harness
        .get_by_label(REQUIREMENT_LABEL)
        .type_text("real-time collaboration");
    harness.run();
    harness
        .get_by_role_and_label(Role::ComboBox, FOLDER_LABEL)
        .click();
    harness.run();
    // Each row carries the path that separates it from the other...
    let labels: Vec<String> = rows
        .iter()
        .map(|row| format!("{} ({})", row.name, row.worktree))
        .collect();
    for label in &labels {
        harness.get_by_role_and_label(Role::MenuItem, label);
    }
    // ...and the chosen one stays readable in the field, so the answer can be
    // checked before Create is pressed.
    harness
        .get_by_role_and_label(Role::MenuItem, &labels[0])
        .click();
    harness.run();
    assert_eq!(
        harness
            .get_by_role_and_label(Role::ComboBox, FOLDER_LABEL)
            .value()
            .as_deref(),
        Some(labels[0].as_str()),
        "the box names the checkout that will receive the spec"
    );
    harness.get_by_label(OK_CREATE).click();
    harness.run();
    assert!(!create_open(&harness.ctx), "Create closed the dialog");
    let text = transcript_text(harness.state().app());
    assert!(
        text.contains(&rows[0].worktree),
        "the first project's root reached the backend: {text}"
    );
    assert!(
        !text.contains(&rows[1].worktree),
        "the identically-named project was not the target: {text}"
    );
}

#[test]
fn test_spec_create_ok_starts_the_generation_with_the_typed_values() {
    let scratch = Scratch::new("create-ok");
    scratch.research("realtime-collab");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    // Each field is clicked before it is typed into: typing goes to whichever
    // field holds the keyboard, which is the one last clicked.
    harness.get_by_label(NAME_LABEL).type_text("websocket");
    harness.run();
    harness.get_by_label(REQUIREMENT_LABEL).click();
    harness.run();
    harness
        .get_by_label(REQUIREMENT_LABEL)
        .type_text("real-time collaboration --not-a-flag");
    harness.run();
    harness
        .get_by_role_and_label(Role::ComboBox, FROM_RESEARCH_LABEL)
        .click();
    harness.run();
    harness
        .get_by_role_and_label(Role::MenuItem, "realtime-collab")
        .click();
    harness.run();
    harness.get_by_label(OK_CREATE).click();
    harness.run();
    assert!(!create_open(&harness.ctx));
    let app = harness.state().app();
    // The dialog's values reached the backend as values: the report names the
    // spec, and the whole requirement - a leading `--` included - is the
    // requirement it names rather than a flag the parser would eat.
    let text = transcript_text(app);
    assert!(text.contains("websocket"), "{text}");
    assert!(text.contains("Generating specification and plan"), "{text}");
    assert!(text.contains("--not-a-flag"), "{text}");
    assert!(text.contains("realtime-collab"), "{text}");
    // Nothing was typed into the prompt: the click is not a command line.
    assert!(app.session.input.is_empty(), "{:?}", app.session.input);
}

#[test]
fn test_spec_create_enter_in_a_field_creates_the_spec() {
    let scratch = Scratch::new("create-enter");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    harness.get_by_label(NAME_LABEL).type_text("websocket");
    harness.run();
    harness.get_by_label(REQUIREMENT_LABEL).click();
    harness.run();
    harness
        .get_by_label(REQUIREMENT_LABEL)
        .type_text("real-time collaboration");
    harness.run();
    // Enter ends a single-line field's edit instead of inserting a newline, so
    // the dialog must read it as the submission; otherwise it only drops the
    // focus and nothing is created.
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(!create_open(&harness.ctx), "Enter submits the dialog");
    let app = harness.state().app();
    let text = transcript_text(app);
    assert!(text.contains("websocket"), "{text}");
    assert!(text.contains("Generating specification"), "{text}");
    assert!(app.session.input.is_empty(), "{:?}", app.session.input);
}

#[test]
fn test_spec_create_enter_with_an_unfinished_dialog_creates_nothing() {
    let scratch = Scratch::new("create-enter-blank");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    harness.get_by_label(NAME_LABEL).type_text("websocket");
    harness.run();
    // The requirement is still blank, so Enter must not get past the same
    // validation the Create button applies.
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(create_open(&harness.ctx), "the dialog stays open");
    assert_eq!(transcript_text(harness.state().app()), "");
}

#[test]
fn test_spec_create_cancel_closes_running_nothing() {
    let scratch = Scratch::new("create-cancel");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    harness.get_by_label(NAME_LABEL).type_text("websocket");
    harness
        .get_by_label(REQUIREMENT_LABEL)
        .type_text("real-time collab");
    harness.run();
    harness.get_by_label(CANCEL_CREATE).click();
    harness.run();
    let app = harness.state().app();
    assert!(
        transcript_text(app).is_empty(),
        "Cancel created nothing: {:?}",
        transcript_text(app)
    );
    assert!(!app.session.is_processing, "no turn was started");
}

#[test]
fn test_spec_create_esc_closes_running_nothing() {
    let scratch = Scratch::new("create-esc");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(!create_open(&harness.ctx));
    assert_eq!(transcript_text(harness.state().app()), "");
}

#[test]
fn test_spec_list_reports_the_projects_specs() {
    let scratch = Scratch::new("list");
    scratch.spec("websocket", "Real-time collaboration", "draft");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "List");
    let text = transcript_text(harness.state().app());
    assert!(text.contains("websocket"), "{text}");
    assert!(text.contains("Real-time collaboration"), "{text}");
    assert!(text.contains("draft"), "{text}");
}

#[test]
fn test_spec_list_with_no_specs_says_so() {
    let scratch = Scratch::new("list-empty");
    std::fs::create_dir_all(scratch.dir.dir().join("specs")).expect("specs root");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "List");
    let text = transcript_text(harness.state().app());
    assert!(text.contains("No specs found"), "{text}");
}

#[test]
fn test_spec_implement_lists_the_specs_and_implements_the_choice() {
    let scratch = Scratch::new("implement");
    scratch
        .spec("alpha", "The alpha spec", "approved")
        .plan("alpha")
        .spec("beta", "The beta spec", "draft")
        .plan("beta");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Implement");
    assert!(implement_open(&harness.ctx));
    assert!(
        harness
            .query_all_by_label(SPEC_IMPLEMENT_TITLE)
            .next()
            .is_some()
    );
    // Both specs are listed, each row naming its status and title: the
    // supporting line is the row's description for a screen reader.
    assert!(harness.query_all_by_label("alpha").next().is_some());
    assert!(harness.query_all_by_label("beta").next().is_some());
    let alpha = harness.get_by_label("alpha");
    assert_eq!(
        alpha.accesskit_node().description().as_deref(),
        Some("approved - The alpha spec")
    );
    harness.get_by_label("beta").click();
    harness.run();
    harness.get_by_label(OK_IMPLEMENT).click();
    harness.run();
    assert!(!implement_open(&harness.ctx));
    // The run started the spec the picker highlighted (beta), not the first
    // one in the list: the plan summary names it and the status line does too.
    let app = harness.state().app();
    let text = transcript_text(app);
    assert!(text.contains("beta"), "{text}");
    assert!(
        app.status.contains("beta"),
        "the chosen spec runs: {}",
        app.status
    );
    assert!(!text.contains("alpha"), "the unchosen spec ran: {text}");
}

#[test]
fn test_spec_implement_does_not_offer_a_closed_spec() {
    let scratch = Scratch::new("implement-closed");
    scratch.spec("done", "Already done", "implemented");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Implement");
    // The spec is listed, so the picker is not empty ...
    assert!(harness.query_all_by_label("done").next().is_some());
    // ... but it cannot be started again: `/spec impl` refuses it.
    assert!(
        harness
            .get_by_label(OK_IMPLEMENT)
            .accesskit_node()
            .is_disabled()
    );
}

#[test]
fn test_spec_implement_with_no_specs_offers_nothing() {
    let scratch = Scratch::new("implement-empty");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Implement");
    assert!(implement_open(&harness.ctx));
    assert!(
        harness
            .get_by_label(OK_IMPLEMENT)
            .accesskit_node()
            .is_disabled()
    );
}

#[test]
fn test_spec_implement_cancel_closes_running_nothing() {
    let scratch = Scratch::new("implement-cancel");
    scratch.spec("alpha", "The alpha spec", "approved");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Implement");
    harness.get_by_label(CANCEL_IMPLEMENT).click();
    harness.run();
    assert!(!implement_open(&harness.ctx));
    let app = harness.state().app();
    assert!(transcript_text(app).is_empty(), "Cancel ran nothing");
    assert!(!app.session.is_processing);
}
