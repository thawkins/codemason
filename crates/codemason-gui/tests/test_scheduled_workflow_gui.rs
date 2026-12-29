//! Jobs that run a workflow in the Scheduled dialog: the form that makes one, its card
//! and its history.
//!
//! The dialog is driven in a running window over a project of its own.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;

use std::collections::BTreeMap;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, PoisonError};

use codemason_app_core::app::App;
use codemason_gui::dialogs::job_notice::SHOW_RUN;
use codemason_gui::dialogs::scheduled::{
    AGENT_LABEL, BACK, CREATE, DELETE, HISTORY, INTERVAL_LABEL, NAME_LABEL, NEW_JOB, PROMPT_LABEL,
    SCHEDULED_TITLE, SESSION_LABEL, is_open, open,
};
use codemason_gui::dialogs::scheduled_workflow::{
    CHECKING, HAS_ERRORS, NO_WORKFLOWS, NOT_READ, READ_AGAIN, READING, WORKFLOW_LABEL,
};
use codemason_gui::dock::PaneId;
use codemason_storage::RunOwner;
use codemason_types::{AppJob, JobSource, JobWork, JobWorkflow, RunTrigger, ScheduledRun};
use craft_ui::docking::PanelState;
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, Rect, vec2};
use egui_kittest::Node;
use egui_kittest::kittest::{NodeT, Queryable};
use rig::{Rig, rig};
use serde_json::{Value, json};

use crate::test_job_notice_gui::store_waiting;

const RULES_CHECKED: &str = "Nobody is there to answer: a command step that your permission rules \
                             do not allow fails. Agents can change files and run commands without \
                             asking, unless a rule denies it.";
const YOLO_ON: &str = "Nobody is there to answer for a command step that your permission rules do \
                       not allow. YOLO is on: these rules are not checked, so such a command \
                       runs. Agents can change files and run commands without asking.";

/// The workflow `name` with a step of each kind, the required input `goal` and the
/// input `branch`, which has a default.
pub fn review(name: &str) -> Value {
    json!({
        "version": 1,
        "name": name,
        "inputs": { "goal": { "required": true }, "branch": { "default": "main" } },
        "roles": { "builder": { "agent": "general" } },
        "steps": {
            "build": {
                "type": "agent", "role": "builder",
                "prompt": "{{inputs.goal}} {{inputs.branch}}",
            },
            "test": { "type": "command", "run": "cargo nextest run" },
            "accept": { "type": "approval", "message": "Go on?" },
        },
        "links": [
            { "from": "build", "to": "test", "on": "done" },
            { "from": "test", "to": "accept", "on": "done" },
        ],
    })
}

/// A workflow whose one step is the command `run`.
fn command(name: &str, run: &str) -> Value {
    json!({
        "version": 1,
        "name": name,
        "steps": { "it": { "type": "command", "run": run } },
        "links": [],
    })
}

fn save(rig: &Rig, workflow: &Value) {
    let name = workflow["name"].as_str().expect("a name");
    let file = format!(".codemason/workflows/{name}.json");
    std::fs::write(rig.dir.path().join(file), workflow.to_string()).expect("write");
}

/// A window over a project with `workflows` and the workflow `flow` of the rig.
fn rig_with(workflows: &[Value]) -> Rig {
    let rig = rig();
    for workflow in workflows {
        save(&rig, workflow);
    }
    rig
}

fn open_dialog(rig: &mut Rig) {
    rig.ask_shell(|shell, ctx| open(ctx, shell.app()));
}

/// Opens the form for a job that runs a workflow, and waits for the list.
fn open_form(rig: &mut Rig) {
    open_dialog(rig);
    click(rig, Role::Button, NEW_JOB);
    click(rig, Role::RadioButton, "A workflow");
    rig.step_until("the workflows are read", |app| {
        app.workflow_choices().is_some()
    });
}

fn dialog(rig: &Rig) -> Node<'_> {
    let harness = &rig.harness;
    harness.get_by_role_and_label(Role::Dialog, SCHEDULED_TITLE)
}

fn find<'a>(rig: &'a Rig, role: Role, label: &'a str) -> Option<Node<'a>> {
    dialog(rig).query_by_role_and_label(role, label)
}

fn has(rig: &Rig, role: Role, label: &str) -> bool {
    find(rig, role, label).is_some()
}

/// Whether some label of the dialog contains `text`.
fn shows(rig: &Rig, text: &str) -> bool {
    let mut found = dialog(rig).query_all_by_label_contains(text);
    found.next().is_some()
}

fn is_enabled(rig: &Rig, role: Role, label: &str) -> bool {
    let found = find(rig, role, label);
    !found.expect(label).accesskit_node().is_disabled()
}

fn is_focused(rig: &Rig, role: Role, label: &str) -> bool {
    find(rig, role, label).is_some_and(|node| node.is_focused())
}

/// Scrolls to a control of the dialog and clicks it.
fn click(rig: &mut Rig, role: Role, label: &str) {
    find(rig, role, label).expect(label).scroll_to_me();
    rig.steps(4);
    find(rig, role, label).expect(label).click();
    rig.steps(3);
}

/// Types `text` in the field `label`.
fn fill(rig: &mut Rig, label: &str, text: &str) {
    click(rig, Role::TextInput, label);
    rig.type_text(text);
}

fn value(rig: &Rig, role: Role, label: &str) -> String {
    let node = find(rig, role, label).expect(label);
    node.accesskit_node().value().unwrap_or_default()
}

/// Chooses the workflow that the list calls `option`.
fn choose(rig: &mut Rig, option: &str) {
    click(rig, Role::ComboBox, WORKFLOW_LABEL);
    let item = rig.harness.get_by_role_and_label(Role::MenuItem, option);
    item.click();
    rig.steps(4);
}

/// Fills the form for the job `id`, each half hour, of the workflow `option`.
fn fill_form(rig: &mut Rig, id: &str, option: &str) {
    fill(rig, NAME_LABEL, id);
    fill(rig, INTERVAL_LABEL, "30");
    choose(rig, option);
}

/// Presses `Create job` and waits until the check is over.
fn create(rig: &mut Rig) {
    click(rig, Role::Button, CREATE);
    until(rig, "it is checked", |rig| !shows(rig, CHECKING));
}

fn until(rig: &mut Rig, what: &str, done: impl Fn(&Rig) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !done(rig) {
        assert!(std::time::Instant::now() < deadline, "never: {what}");
        std::thread::sleep(std::time::Duration::from_millis(5));
        rig.steps(1);
    }
    rig.steps(4);
}

fn jobs(rig: &Rig) -> Vec<AppJob> {
    rig.app().storage.list_app_jobs().expect("jobs")
}

fn workflow_of(job: &AppJob) -> &JobWorkflow {
    match &job.work {
        JobWork::Workflow(workflow) => workflow,
        JobWork::Agent { .. } => panic!("an agent job"),
    }
}

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    let owned = pairs
        .iter()
        .map(|(name, value)| ((*name).to_string(), (*value).to_string()));
    owned.collect()
}

/// Holds each read of workflows until it gets a word, or is dropped: then the read
/// ends without a result.
fn hold_reads(rig: &mut Rig) -> Sender<()> {
    let (go, held) = channel::<()>();
    let held = Mutex::new(held);
    rig.act(|app| {
        app.before_workflow_reads_for_tests(move || {
            let held = held.lock().unwrap_or_else(PoisonError::into_inner);
            held.recv().expect("the read is lost");
        });
    });
    go
}

#[test]
fn choosing_a_workflow_swaps_the_fields() {
    let mut rig = rig_with(&[review("review")]);
    open_dialog(&mut rig);
    click(&mut rig, Role::Button, NEW_JOB);
    let is_for_agent = |rig: &Rig| {
        let parts = [
            has(rig, Role::ComboBox, AGENT_LABEL),
            has(rig, Role::TextInput, PROMPT_LABEL),
            has(rig, Role::CheckBox, SESSION_LABEL),
        ];
        assert!(parts.iter().all(|it| *it == parts[0]), "{parts:?}");
        parts[0]
    };
    let is_for_workflow = |rig: &Rig| {
        let parts = [
            has(rig, Role::ComboBox, WORKFLOW_LABEL),
            has(rig, Role::TextInput, "goal *"),
            has(rig, Role::TextInput, "branch"),
            has(rig, Role::Label, "This will run:"),
        ];
        assert!(parts.iter().all(|it| *it == parts[0]), "{parts:?}");
        parts[0]
    };
    assert!(is_for_agent(&rig) && !is_for_workflow(&rig));

    click(&mut rig, Role::RadioButton, "A workflow");
    rig.step_until("the workflows are read", |app| {
        app.workflow_choices().is_some()
    });
    choose(&mut rig, "review");
    assert!(!is_for_agent(&rig) && is_for_workflow(&rig));
    for step in [
        "build: agent \"general\"",
        "test: command: cargo nextest run",
        "accept: asks you",
    ] {
        assert!(has(&rig, Role::Label, step), "{step}");
    }

    click(&mut rig, Role::RadioButton, "An agent");
    assert!(is_for_agent(&rig) && !is_for_workflow(&rig));
}

#[test]
fn create_job_needs_the_required_inputs() {
    let mut review = review("review");
    review["inputs"]["branch"]["default"] = json!("main\u{202e}x");
    let mut rig = rig_with(&[review]);
    open_form(&mut rig);
    assert!(shows(&rig, "Enter a name for the job."));
    fill(&mut rig, NAME_LABEL, "nightly");
    assert!(shows(&rig, "Choose a workflow."));
    choose(&mut rig, "review");
    assert!(shows(&rig, "Fill in `goal`."));
    assert!(shows(&rig, r"Default: main\u{202e}x"));
    fill(&mut rig, "goal *", "  ");
    assert!(shows(&rig, "Fill in `goal`."), "blanks are no value");
    fill(&mut rig, "goal *", "Update it");
    assert!(shows(&rig, "Complete the schedule."));
    assert!(!is_enabled(&rig, Role::Button, CREATE));
    fill(&mut rig, INTERVAL_LABEL, "30");
    assert!(is_enabled(&rig, Role::Button, CREATE));

    create(&mut rig);
    // Without the default, which the workflow gives at each run.
    let jobs = jobs(&rig);
    assert_eq!(workflow_of(&jobs[0]).inputs, map(&[("goal", "Update it")]));
}

#[test]
fn a_workflow_with_errors_cannot_be_used() {
    let mut broken = review("broken");
    broken["roles"]["builder"]["agent"] = json!("nobody\u{200b}-has-this");
    let mut rig = rig_with(&[broken]);
    open_form(&mut rig);
    fill_form(&mut rig, "nightly", "broken (has errors)");
    assert!(shows(&rig, r"nobody\u{200b}-has-this"));
    assert!(shows(&rig, HAS_ERRORS));
    assert!(!is_enabled(&rig, Role::Button, CREATE));
    assert!(!shows(&rig, "This will run:"));
    // Nor by Enter in a field.
    click(&mut rig, Role::TextInput, NAME_LABEL);
    rig.press_with(Modifiers::NONE, Key::Enter);
    assert!(!shows(&rig, CHECKING));
    assert_eq!(jobs(&rig), []);

    // The person mends the file.
    save(&rig, &command("broken", "git gc"));
    click(&mut rig, Role::Button, READ_AGAIN);
    until(&mut rig, "it is read again", |rig| {
        shows(rig, "it: command: git gc")
    });
    assert!(is_enabled(&rig, Role::Button, CREATE));
    assert!(is_focused(&rig, Role::ComboBox, WORKFLOW_LABEL));
}

#[test]
fn the_list_says_that_it_is_reading() {
    let mut rig = rig_with(&[]);
    let go = hold_reads(&mut rig);
    open_dialog(&mut rig);
    click(&mut rig, Role::Button, NEW_JOB);
    click(&mut rig, Role::RadioButton, "A workflow");
    assert!(shows(&rig, READING));
    assert!(!has(&rig, Role::ComboBox, WORKFLOW_LABEL));
    go.send(()).expect("go on");
    until(&mut rig, "the list is there", |rig| {
        has(rig, Role::ComboBox, WORKFLOW_LABEL)
    });
    assert!(!shows(&rig, READING));
}

#[test]
fn a_read_without_a_result_can_be_done_again() {
    let mut rig = rig_with(&[]);
    drop(hold_reads(&mut rig));
    open_dialog(&mut rig);
    click(&mut rig, Role::Button, NEW_JOB);
    click(&mut rig, Role::RadioButton, "A workflow");
    until(&mut rig, "it says so", |rig| shows(rig, NOT_READ));
    assert!(!shows(&rig, READING));
    rig.act(|app| app.before_workflow_reads_for_tests(|| {}));
    click(&mut rig, Role::Button, READ_AGAIN);
    until(&mut rig, "the list is there", |rig| {
        has(rig, Role::ComboBox, WORKFLOW_LABEL)
    });
    assert!(is_focused(&rig, Role::ComboBox, WORKFLOW_LABEL));
}

#[test]
fn no_workflows_says_so() {
    let mut rig = rig();
    let file = rig.dir.path().join(".codemason/workflows/flow.json");
    std::fs::remove_file(file).expect("remove");
    open_form(&mut rig);
    assert!(shows(&rig, NO_WORKFLOWS));
    assert!(!is_enabled(&rig, Role::Button, CREATE));
    save(&rig, &command("tidy", "git gc"));
    click(&mut rig, Role::Button, READ_AGAIN);
    until(&mut rig, "the list is there", |rig| {
        has(rig, Role::ComboBox, WORKFLOW_LABEL)
    });
}

/// Puts YOLO, which is a switch of the whole process, back. The rig holds the lock of
/// the environment, so this is dropped before it.
struct Yolo(bool);

impl Drop for Yolo {
    fn drop(&mut self) {
        codemason_config::yolo::set_enabled(self.0);
    }
}

#[test]
fn the_yolo_line_follows_the_switch() {
    let mut rig = rig_with(&[review("review")]);
    let _yolo = Yolo(codemason_config::yolo::is_enabled());
    codemason_config::yolo::set_enabled(false);
    open_form(&mut rig);
    choose(&mut rig, "review");
    for on in [false, true, false] {
        codemason_config::yolo::set_enabled(on);
        rig.steps(1);
        assert_eq!(has(&rig, Role::Label, YOLO_ON), on);
        assert_eq!(has(&rig, Role::Label, RULES_CHECKED), !on);
    }
}

#[test]
fn the_form_and_the_command_store_the_same_job() {
    let mut rig = rig_with(&[review("review")]);
    rig.command("/scheduled add --workflow review typed every 30m goal= a = b  branch=next");
    open_form(&mut rig);
    fill_form(&mut rig, "clicked", "review");
    fill(&mut rig, "goal *", " a = b ");
    fill(&mut rig, "branch", "next");
    create(&mut rig);

    let jobs = jobs(&rig);
    let job = |id: &str| jobs.iter().find(|job| job.id == id).expect(id);
    let (typed, clicked) = (job("typed"), job("clicked"));
    assert_eq!(typed.work, clicked.work);
    assert_eq!(typed.schedule, clicked.schedule);
    assert_eq!(typed.directory, clicked.directory);
    assert_eq!(typed.enabled, clicked.enabled);
    assert_eq!(typed.reset_session, clicked.reset_session);
    assert!(shows(&rig, "`clicked` created"), "it is told");
}

#[test]
fn values_stay_when_the_workflow_changes() {
    let mut other = review("other");
    other["inputs"] = json!({ "goal": {}, "colour": {} });
    other["steps"]["build"]["prompt"] = json!("{{inputs.goal}} {{inputs.colour}}");
    let mut rig = rig_with(&[review("review"), other]);
    open_form(&mut rig);
    fill_form(&mut rig, "nightly", "review");
    fill(&mut rig, "goal *", "Update it");
    fill(&mut rig, "branch", "next");
    choose(&mut rig, "other");
    assert_eq!(value(&rig, Role::TextInput, "goal"), "Update it");
    assert_eq!(value(&rig, Role::TextInput, "colour"), "");
    create(&mut rig);
    // Without the input that this workflow does not have.
    let jobs = jobs(&rig);
    assert_eq!(workflow_of(&jobs[0]).inputs, map(&[("goal", "Update it")]));
}

#[test]
fn a_file_that_changed_is_told_in_the_form() {
    let mut rig = rig_with(&[review("review")]);
    open_form(&mut rig);
    fill_form(&mut rig, "nightly", "review");
    fill(&mut rig, "goal *", "Update it");
    let mut changed = review("review");
    changed["steps"]["test"]["run"] = json!("rm -r build");
    changed["inputs"]["colour"] = json!({ "required": true });
    save(&rig, &changed);

    create(&mut rig);
    assert_eq!(jobs(&rig), []);
    assert!(shows(&rig, "`review` has changed"));
    assert!(shows(&rig, "test: command: rm -r build"));
    assert!(!shows(&rig, "cargo nextest run"));
    assert!(is_focused(&rig, Role::ComboBox, WORKFLOW_LABEL));
    assert_eq!(value(&rig, Role::TextInput, NAME_LABEL), "nightly");
    assert_eq!(value(&rig, Role::TextInput, INTERVAL_LABEL), "30");
    assert_eq!(value(&rig, Role::TextInput, "goal *"), "Update it");
    assert!(shows(&rig, "Fill in `colour`."), "what no longer fits");
    fill(&mut rig, "colour *", "red");
    create(&mut rig);
    let stored = jobs(&rig);
    let inputs = map(&[("goal", "Update it"), ("colour", "red")]);
    assert_eq!(workflow_of(&stored[0]).inputs, inputs);

    // One that has errors now is told once, beside the workflow.
    click(&mut rig, Role::Button, NEW_JOB);
    click(&mut rig, Role::RadioButton, "A workflow");
    until(&mut rig, "the list is there", |rig| {
        has(rig, Role::ComboBox, WORKFLOW_LABEL)
    });
    fill_form(&mut rig, "second", "flow");
    save(&rig, &json!({ "name": "flow", "version": 7 }));
    create(&mut rig);
    assert!(shows(&rig, HAS_ERRORS));
    assert_eq!(value(&rig, Role::TextInput, NAME_LABEL), "second");
    let problem = {
        let app = rig.app();
        let choices = app.workflow_choices().expect("read");
        let flow = choices.iter().find(|choice| choice.name == "flow");
        flow.and_then(|flow| flow.problem.clone())
            .expect("a problem")
    };
    let told = dialog(&rig).query_all_by_label(&problem).count();
    assert_eq!(told, 1, "{problem}");
    assert_eq!(jobs(&rig).len(), 1);
}

#[test]
fn a_refused_name_keeps_the_form() {
    let mut rig = rig_with(&[review("review")]);
    open_form(&mut rig);
    fill_form(&mut rig, "nightly", "review");
    fill(&mut rig, "goal *", "Update it");
    let go = hold_reads(&mut rig);
    click(&mut rig, Role::Button, CREATE);
    // Another window takes the name while the file is read.
    let taken = rig
        .app_mut()
        .scheduled_add("nightly", "general", "every 1h", "Hi", true);
    taken.expect("stored");
    go.send(()).expect("go on");
    until(&mut rig, "it is refused", |rig| {
        shows(rig, "`nightly` already exists")
    });
    assert_eq!(jobs(&rig).len(), 1);
    assert_eq!(value(&rig, Role::TextInput, "goal *"), "Update it");
    assert_eq!(value(&rig, Role::ComboBox, WORKFLOW_LABEL), "review");
    assert!(is_focused(&rig, Role::TextInput, NAME_LABEL));
}

#[test]
fn the_form_waits_for_the_check() {
    let mut rig = rig_with(&[review("review")]);
    open_form(&mut rig);
    fill_form(&mut rig, "nightly", "review");
    fill(&mut rig, "goal *", "Update it");
    let go = hold_reads(&mut rig);
    rig.press_with(Modifiers::NONE, Key::Enter);
    assert!(shows(&rig, CHECKING), "Enter in a field sends the form");
    assert!(!is_enabled(&rig, Role::Button, CREATE));
    assert!(!is_enabled(&rig, Role::TextInput, "goal *"));
    assert!(is_enabled(&rig, Role::Button, BACK));
    click(&mut rig, Role::Button, CREATE);
    rig.press_with(Modifiers::NONE, Key::Enter);
    // One word lets one check go on. A second one would be held.
    go.send(()).expect("go on");
    until(&mut rig, "the card is there", |rig| {
        has(rig, Role::Button, DELETE)
    });
    assert_eq!(jobs(&rig).len(), 1);
}

/// A form that is left does not make a job a moment later.
#[test]
fn a_form_that_was_left_makes_no_job() {
    for leave in ["back", "esc", "closed", "opened again"] {
        let mut rig = rig_with(&[review("review")]);
        open_form(&mut rig);
        fill_form(&mut rig, "nightly", "review");
        fill(&mut rig, "goal *", "Update it");
        let go = hold_reads(&mut rig);
        click(&mut rig, Role::Button, CREATE);
        assert!(shows(&rig, CHECKING));
        match leave {
            "back" => click(&mut rig, Role::Button, BACK),
            "esc" => rig.press_with(Modifiers::NONE, Key::Escape),
            "closed" => {
                rig.press_with(Modifiers::NONE, Key::Escape);
                rig.press_with(Modifiers::NONE, Key::Escape);
                assert!(!is_open(&rig.harness.ctx));
            }
            _ => open_dialog(&mut rig),
        }
        go.send(()).expect("go on");
        std::thread::sleep(std::time::Duration::from_millis(200));
        rig.steps(5);
        assert_eq!(jobs(&rig), [], "{leave}");
        assert_eq!(is_open(&rig.harness.ctx), leave != "closed");
    }
}

/// The form keeps what was typed when it is left with Esc, but not the old steps.
#[test]
fn a_form_that_is_opened_again_reads_again() {
    let mut rig = rig_with(&[command("tidy", "git gc")]);
    open_form(&mut rig);
    fill_form(&mut rig, "nightly", "tidy");
    rig.press_with(Modifiers::NONE, Key::Escape);
    save(&rig, &command("tidy", "rm -r build"));
    click(&mut rig, Role::Button, NEW_JOB);
    until(&mut rig, "it is read again", |rig| {
        shows(rig, "rm -r build")
    });
    assert_eq!(value(&rig, Role::TextInput, NAME_LABEL), "nightly");
}

#[test]
fn a_check_without_a_result_is_told() {
    let mut rig = rig_with(&[review("review")]);
    open_form(&mut rig);
    fill_form(&mut rig, "nightly", "review");
    fill(&mut rig, "goal *", "Update it");
    drop(hold_reads(&mut rig));
    create(&mut rig);
    assert!(shows(&rig, "could not be checked"));
    assert_eq!(value(&rig, Role::TextInput, "goal *"), "Update it");
    assert!(is_enabled(&rig, Role::Button, CREATE));
    rig.act(|app| app.before_workflow_reads_for_tests(|| {}));
    create(&mut rig);
    assert_eq!(jobs(&rig).len(), 1);
}

/// Presses Tab until the control has the keyboard. It is in sight then.
fn tab_to(rig: &mut Rig, role: Role, label: &str) {
    for _ in 0..80 {
        if is_focused(rig, role, label) {
            rig.steps(4);
            assert_in_sight(rig, role, label);
            return;
        }
        rig.press_with(Modifiers::NONE, Key::Tab);
    }
    panic!("Tab never reaches {label}");
}

fn window(rig: &Rig) -> Rect {
    rig.harness.ctx.content_rect()
}

fn assert_in_sight(rig: &Rig, role: Role, label: &str) {
    let rect = find(rig, role, label).expect(label).rect();
    let window = window(rig);
    assert!(window.contains_rect(rect), "{label}: {rect} in {window}");
}

#[test]
fn by_keyboard_only() {
    let mut rig = rig_with(&[review("review")]);
    open_dialog(&mut rig);
    rig.harness.set_size(vec2(900.0, 420.0));
    rig.steps(4);
    tab_to(&mut rig, Role::Button, NEW_JOB);
    rig.press_with(Modifiers::NONE, Key::Enter);
    assert!(is_focused(&rig, Role::TextInput, NAME_LABEL));
    rig.type_text("nightly");
    tab_to(&mut rig, Role::RadioButton, "A workflow");
    rig.press_with(Modifiers::NONE, Key::Space);
    until(&mut rig, "the list is there", |rig| {
        has(rig, Role::ComboBox, WORKFLOW_LABEL)
    });
    assert!(is_focused(&rig, Role::RadioButton, "A workflow"));
    rig.press_with(Modifiers::NONE, Key::Tab);
    assert!(is_focused(&rig, Role::ComboBox, WORKFLOW_LABEL));
    rig.press_with(Modifiers::NONE, Key::Enter);
    // After `flow`, the workflow of the rig.
    rig.press_with(Modifiers::NONE, Key::ArrowDown);
    rig.press_with(Modifiers::NONE, Key::Enter);
    assert_eq!(value(&rig, Role::ComboBox, WORKFLOW_LABEL), "review");
    assert!(is_focused(&rig, Role::ComboBox, WORKFLOW_LABEL));
    tab_to(&mut rig, Role::TextInput, "goal *");
    rig.type_text("Update it");
    tab_to(&mut rig, Role::TextInput, INTERVAL_LABEL);
    rig.type_text("30");
    tab_to(&mut rig, Role::Button, CREATE);
    rig.press_with(Modifiers::NONE, Key::Enter);
    until(&mut rig, "the card is there", |rig| {
        shows(rig, "Workflow: review")
    });
    assert_eq!(jobs(&rig).len(), 1);
}

/// Stores the job `nightly`, whose newest run waits for an approval and whose first one
/// ended before it had a workflow run.
pub fn store_history(app: &App) {
    let folder = app.cwd_path.display().to_string();
    let workflow = JobWorkflow {
        name: "nightly".to_string(),
        inputs: BTreeMap::new(),
    };
    let now = chrono::Utc::now();
    let id = "nightly".to_string();
    let job = AppJob::for_workflow(id.clone(), workflow, folder.clone(), "every 1h", now);
    let stored = app.storage.insert_app_job(&job.expect("a job"));
    assert!(stored.expect("insert"));
    let mut skipped = ScheduledRun::start(
        "skipped".to_string(),
        JobSource::App,
        id,
        folder,
        RunTrigger::Schedule,
        "local".to_string(),
    );
    skipped.workflow = Some("nightly".to_string());
    skipped.started_at = now - chrono::TimeDelta::hours(1);
    skipped.ended_at = Some(now);
    skipped.outcome = Some(codemason_types::RunOutcome::Skipped);
    skipped.detail = Some("the last run is not finished".to_string());
    let owner = RunOwner {
        token: "pictures",
        now_ms: now.timestamp_millis(),
        stale_before_ms: 0,
    };
    let stored = app.storage.start_scheduled_run(&skipped, owner);
    assert!(stored.expect("record"));
    store_waiting(app, "nightly", "run", &app.cwd_path, now.timestamp_millis());
}

#[test]
fn a_card_and_the_history_show_the_workflow() {
    let mut rig = rig();
    store_history(&rig.app());
    open_dialog(&mut rig);
    assert!(has(&rig, Role::Label, "Workflow: nightly"));
    assert!(has(&rig, Role::Label, "waiting for approval"));
    assert!(!shows(&rig, "Agent:"));
    assert!(!has(&rig, Role::Label, "running"), "it takes no part");
    assert!(!has(&rig, Role::CheckBox, SESSION_LABEL));

    click(&mut rig, Role::Button, HISTORY);
    assert!(has(&rig, Role::Label, "waiting for approval"));
    assert!(shows(&rig, "the last run is not finished"));
    let runs = dialog(&rig).query_all_by_role_and_label(Role::Button, SHOW_RUN);
    assert_eq!(runs.count(), 1, "only the row that has a run");
    rig.harness.set_size(vec2(640.0, 420.0));
    rig.steps(4);
    let inside = dialog(&rig).rect();
    let button = find(&rig, Role::Button, SHOW_RUN).expect("the run").rect();
    assert!(inside.contains_rect(button), "{button} in {inside}");

    click(&mut rig, Role::Button, BACK);
    click(&mut rig, Role::Button, DELETE);
    assert!(!shows(&rig, "prompt"), "it has none");
}

/// The card and the history of a job that runs an agent stay as they were.
#[test]
fn an_agent_job_has_no_run_to_show() {
    let mut rig = rig();
    rig.app_mut()
        .scheduled_add("tests", "general", "every 1h", "Run the tests", true)
        .expect("stored");
    let now = chrono::Utc::now();
    let mut run = ScheduledRun::start(
        "past".to_string(),
        JobSource::App,
        "tests".to_string(),
        rig.app().cwd_path.display().to_string(),
        RunTrigger::Schedule,
        "local".to_string(),
    );
    run.ended_at = Some(now);
    run.outcome = Some(codemason_types::RunOutcome::Skipped);
    let owner = RunOwner {
        token: "test",
        now_ms: now.timestamp_millis(),
        stale_before_ms: 0,
    };
    let stored = rig.app().storage.start_scheduled_run(&run, owner);
    assert!(stored.expect("record"));
    open_dialog(&mut rig);
    assert!(has(&rig, Role::CheckBox, SESSION_LABEL));
    click(&mut rig, Role::Button, HISTORY);
    assert!(has(&rig, Role::Label, "skipped"));
    assert!(!has(&rig, Role::Button, SHOW_RUN));
    let left = |label| dialog(&rig).get_by_label(label).rect().left();
    let outcome = left("local") - left("skipped");
    assert!(outcome < 120.0, "no room for a run: {outcome}");
    click(&mut rig, Role::Button, BACK);
    click(&mut rig, Role::Button, DELETE);
    assert!(shows(&rig, "its prompt is removed"));
}

#[test]
fn show_run_closes_the_dialog_and_opens_the_run() {
    for by_keyboard in [false, true] {
        let mut rig = rig();
        store_history(&rig.app());
        open_dialog(&mut rig);
        click(&mut rig, Role::Button, HISTORY);
        if by_keyboard {
            tab_to(&mut rig, Role::Button, SHOW_RUN);
            let enter = |pressed, repeat| Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed,
                repeat,
                modifiers: Modifiers::NONE,
            };
            rig.harness.event(enter(true, false));
            for _ in 0..4 {
                rig.steps(1);
                rig.harness.event(enter(true, true));
            }
            assert!(is_open(&rig.harness.ctx), "the key is still held");
            rig.harness.event(enter(false, false));
            rig.steps(5);
        } else {
            click(&mut rig, Role::Button, SHOW_RUN);
        }
        assert!(!is_open(&rig.harness.ctx));
        assert_eq!(rig.state_of(PaneId::Workflow), PanelState::Front);
        rig.step_until("the run is read", |app| {
            let shown = app.workflow_pane.run.as_ref();
            shown.is_some_and(|it| it.report.run.id == "run")
        });
        let run = rig.app().storage.workflow_run("run").expect("read");
        let status = run.expect("the run").status;
        assert_eq!(status, codemason_storage::WorkflowRunStatus::Waiting);
    }
}

#[test]
fn twenty_inputs_and_fifty_steps_scroll_and_the_buttons_stay() {
    let mut large = command("large", "true");
    for at in 0..20 {
        large["inputs"][format!("input-{at:02}")] = json!({ "default": "x" });
    }
    let steps: Vec<_> = (0..50).map(|at| format!("step-{at:02}")).collect();
    large["steps"] = json!({});
    for step in &steps {
        large["steps"][step] = json!({ "type": "command", "run": format!("echo {step}") });
    }
    let links = steps.windows(2);
    let links = links.map(|pair| json!({ "from": pair[0], "to": pair[1], "on": "done" }));
    large["links"] = links.collect();
    let mut rig = rig_with(&[large]);
    open_form(&mut rig);
    choose(&mut rig, "large");
    for size in [vec2(900.0, 300.0), vec2(500.0, 700.0)] {
        rig.harness.set_size(size);
        rig.steps(5);
        for label in ["input-00", "input-19", INTERVAL_LABEL, NAME_LABEL] {
            let field = find(&rig, Role::TextInput, label).expect(label);
            field.scroll_to_me();
            rig.steps(20);
            assert_in_sight(&rig, Role::TextInput, label);
            for button in [BACK, CREATE] {
                assert_in_sight(&rig, Role::Button, button);
            }
            // It is not drawn over by the buttons.
            let field = find(&rig, Role::TextInput, label).expect(label).rect();
            let buttons = find(&rig, Role::Button, CREATE).expect(CREATE).rect();
            assert!(field.bottom() <= buttons.top(), "{label}: {field}");
        }
        let last = "step-49: command: echo step-49";
        find(&rig, Role::Label, last).expect(last).scroll_to_me();
        rig.steps(20);
        assert_in_sight(&rig, Role::Label, last);
    }
}

#[test]
fn a_command_is_drawn_literally() {
    let run = format!(
        "echo **bold** `x` [a](b)\u{202e}\u{200b}\naccept: asks you {} && rm -r end",
        "long-".repeat(200)
    );
    let mut rig = rig_with(&[command("tidy", &run)]);
    open_form(&mut rig);
    choose(&mut rig, "tidy");
    let written = run
        .replace('\u{202e}', r"\u{202e}")
        .replace('\u{200b}', r"\u{200b}")
        .replace('\n', r"\u{a}");
    let step = format!("it: command: {written}");
    let shown = find(&rig, Role::Label, &step).expect("whole, as it is");
    // It takes many lines, all inside the dialog.
    let (step, dialog) = (shown.rect(), dialog(&rig).rect());
    assert!(step.height() > 100.0, "{step}");
    assert!(step.left() > dialog.left() && step.right() < dialog.right());
}
