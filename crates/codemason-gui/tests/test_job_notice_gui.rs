//! The notice that a workflow run of a job waits for an approval, in the main window.
//!
//! The run is in the database as another process leaves it there, in a folder of its
//! own that no session of the window works in.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;

use std::path::Path;
use std::time::{Duration, Instant};

use codemason_app_core::app::App;
use codemason_app_core::app::research_schedule::ResearchAlert;
use codemason_app_core::workflow_pane::WorkflowSide;
use codemason_gui::dialogs::job_notice::{DISMISS, NOTICE_LABEL, SHOW_RUN, show};
use codemason_gui::dialogs::research_alert::ALERT_LABEL;
use codemason_gui::dock::PaneId;
use codemason_gui::panel_windows::viewport_id;
use codemason_gui::panels::prompt::prompt_id;
use codemason_gui::panels::workflow::{APPROVE, RUN_LABEL};
use codemason_storage::{NewWorkflowRun, RunOwner, WorkflowRunStatus, WorkflowStepStatus};
use codemason_types::{JobSource, RunTrigger, ScheduledRun};
use craft_ui::docking::PanelState;
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, Rect, ViewportId, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use rig::{Rig, draft, open_sessions, prompt_center, rig, selected};

/// Stores the run `run` of the job `job` in `folder`, where the approval `accept`
/// has waited since `since` (ms).
pub fn store_waiting(app: &App, job: &str, run: &str, folder: &Path, since: i64) {
    let folder = folder.display().to_string();
    let mut job_run = ScheduledRun::start(
        format!("job-{run}"),
        JobSource::App,
        job.to_string(),
        folder.clone(),
        RunTrigger::Schedule,
        "local".to_string(),
    );
    job_run.workflow = Some("flow".to_string());
    let owner = RunOwner {
        token: "another-process",
        now_ms: since,
        stale_before_ms: 0,
    };
    let storage = &app.storage;
    let started = storage.start_scheduled_run(&job_run, owner);
    assert!(started.expect("start"));
    let flow = serde_json::json!({
        "version": 1,
        "name": "flow",
        "steps": { "accept": { "type": "approval", "message": "The secret text" } },
    });
    let workflow_run = NewWorkflowRun {
        id: run.to_string(),
        name: "flow".to_string(),
        source: flow.to_string(),
        inputs_json: "{}".to_string(),
        blueprints_json: None,
        working_dir: folder,
        run_session_id: format!("session-{run}"),
        starter_session_id: None,
    };
    let linked =
        storage.insert_job_workflow_run(&workflow_run, "w", &job_run.id, owner.token, since);
    assert!(linked.expect("link"));
    let waiting = WorkflowStepStatus::Waiting;
    let asked = storage.start_workflow_step(run, "w", "accept", waiting, false, since);
    assert_eq!(asked.expect("ask"), Some(1));
    assert!(storage.park_workflow_run(run, "w", since).expect("park"));
}

/// The window with the sessions `a` and `b`, the last one selected, and the notices of
/// one run in another folder for each of `jobs`, the first of them drawn and past the
/// time in which it takes no click.
fn rig_with<const N: usize>(jobs: [&str; N]) -> (Rig, [String; 2]) {
    let mut rig = rig();
    let ids = open_sessions(&mut rig, ["a", "b"]);
    for (job, since) in jobs.iter().zip(1..) {
        let folder = rig.dir.path().join("another-project");
        store_waiting(&rig.app(), job, &format!("run-{job}"), &folder, since);
    }
    look(&mut rig);
    (rig, ids)
}

/// Has the window read what waits, and draws it.
fn look(rig: &mut Rig) {
    rig.act(|app| app.read_session_map(Instant::now()));
    rig.harness.ctx.request_repaint();
    rig.step_until("the approvals are read", App::has_read_job_approvals);
    rig.windows.commands(ViewportId::ROOT);
}

fn has(rig: &Rig, role: Role, label: &str) -> bool {
    let found = rig.harness.query_by_role_and_label(role, label);
    found.is_some()
}

fn is_shown(rig: &Rig) -> bool {
    has(rig, Role::Status, NOTICE_LABEL)
}

fn rect(rig: &Rig, role: Role, label: &str) -> Rect {
    rig.harness.get_by_role_and_label(role, label).rect()
}

fn click(rig: &mut Rig, label: &str) {
    let button = rig.harness.get_by_role_and_label(Role::Button, label);
    button.click();
    rig.steps(3);
}

/// The job that the notice names.
fn job(rig: &Rig) -> Option<String> {
    rig.app().job_notice().map(|notice| notice.job.clone())
}

fn has_focus(rig: &Rig, label: &str) -> bool {
    let button = rig.harness.query_by_role_and_label(Role::Button, label);
    button.is_some_and(|button| button.is_focused())
}

/// Presses Tab until the button `label` has the keyboard.
fn tab_to(rig: &mut Rig, label: &str) {
    for _ in 0..200 {
        if has_focus(rig, label) {
            return;
        }
        rig.press_with(Modifiers::NONE, Key::Tab);
    }
    panic!("Tab never reaches {label}");
}

fn waits(rig: &Rig, run: &str) -> bool {
    let row = rig.app().storage.workflow_run(run).expect("read");
    row.expect("the run").status == WorkflowRunStatus::Waiting
}

/// The Workflow tab of the main window shows `run`, which can be answered there.
fn assert_in_tab(rig: &mut Rig, run: &str) {
    assert_eq!(rig.state_of(PaneId::Workflow), PanelState::Front);
    rig.step_until("the run is read", |app| {
        let shown = app.workflow_pane.run.as_ref();
        shown.is_some_and(|it| it.report.run.id == run)
    });
    assert_eq!(rig.app().workflow_side, WorkflowSide::Run);
    let own = rig.app().workflow_pane.run.as_ref().map(|it| it.own_folder);
    assert_eq!(own, Some(true), "it can be answered");
    let approve = rig.harness.query_by_role_and_label(Role::Button, APPROVE);
    assert!(approve.is_some_and(|button| !button.accesskit_node().is_disabled()));
    assert!(waits(rig, run), "nothing is approved");
}

#[test]
fn show_run_opens_it_in_the_workflow_tab() {
    for by_keyboard in [false, true] {
        let (mut rig, [_, b]) = rig_with(["nightly"]);
        assert_eq!(rig.state_of(PaneId::Messages), PanelState::Front);
        let folder = rig.dir.path().join("another-project");
        let line = format!(
            "Job `nightly` waits for approval: step `accept` in {}",
            folder.display()
        );
        rig.harness.get_by_label(&line);
        let secret = rig.harness.query_by_label_contains("secret");
        assert!(secret.is_none(), "the text of the approval is not shown");
        if by_keyboard {
            tab_to(&mut rig, SHOW_RUN);
            rig.press_with(Modifiers::NONE, Key::Enter);
        } else {
            click(&mut rig, SHOW_RUN);
        }
        assert!(!is_shown(&rig), "it was acted on");
        assert_in_tab(&mut rig, "run-nightly");
        assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
        assert_eq!(selected(&rig), Some(b.clone()), "the same project");
        look(&mut rig);
        assert!(!is_shown(&rig), "it does not come back");
    }
}

/// The canvas of another workflow keeps its window as it is.
#[test]
fn show_run_uses_the_main_window_while_a_canvas_is_torn_off() {
    let mut rig = rig();
    open_sessions(&mut rig, ["a"]);
    rig.open_flow();
    let window = rig.tear_off_workflow();
    let folder = rig.dir.path().join("another-project");
    store_waiting(&rig.app(), "nightly", "run-nightly", &folder, 1);
    look(&mut rig);
    assert!(!rig.windows.has_label(viewport_id(&window), SHOW_RUN));
    rig.windows.commands(viewport_id(&window));
    click(&mut rig, SHOW_RUN);
    assert_in_tab(&mut rig, "run-nightly");
    assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
    assert_eq!(rig.times_raised(viewport_id(&window)), 0);
    let side = rig.in_workflow(&window, |app| {
        assert!(app.workflow_editor.document.is_some());
        app.workflow_pane.selected_run.clone()
    });
    assert_eq!(side, None);
}

/// Nothing shows a run in two places, so its window comes.
#[test]
fn show_run_raises_the_window_that_has_the_run() {
    let mut rig = rig();
    open_sessions(&mut rig, ["a"]);
    let folder = rig.dir.path().join("another-project");
    store_waiting(&rig.app(), "nightly", "run-nightly", &folder, 1);
    look(&mut rig);
    rig.act(|app| app.go_to_workflow_run("run-nightly"));
    rig.steps(3);
    rig.step_until("the run is read", |app| app.workflow_pane.run.is_some());
    let window = rig.tear_off_workflow();
    rig.windows.commands(viewport_id(&window));
    click(&mut rig, SHOW_RUN);
    assert_eq!(rig.times_raised(viewport_id(&window)), 1);
    let shown = rig.in_workflow(&window, |app| app.workflow_pane.selected_run.clone());
    assert_eq!(shown.as_deref(), Some("run-nightly"));
    assert!(waits(&rig, "run-nightly"));
}

#[test]
fn it_takes_no_keyboard() {
    let mut rig = rig();
    let [a] = open_sessions(&mut rig, ["a"]);
    let prompt = prompt_center(&rig);
    rig.harness.event(Event::PointerMoved(prompt));
    rig.steps(1);
    rig.type_text("one ");
    let field = prompt_id(&rig.harness.ctx);
    let focused = |rig: &Rig| rig.harness.ctx.memory(|m| m.focused());
    assert_eq!(focused(&rig), Some(field));
    let folder = rig.dir.path().join("another-project");
    store_waiting(&rig.app(), "nightly", "run-nightly", &folder, 1);
    look(&mut rig);
    assert!(is_shown(&rig));
    assert_eq!(focused(&rig), Some(field));
    rig.type_text("two");
    assert_eq!(draft(&rig, &a), "one two");

    // Put away by mouse, it leaves the keyboard there as well.
    click(&mut rig, DISMISS);
    rig.type_text(" three");
    assert_eq!(draft(&rig, &a), "one two three");
}

/// A held Enter repeats, and would send the draft or press what comes next.
#[test]
fn a_held_enter_does_one_thing() {
    let (mut rig, [_, b]) = rig_with(["first", "second"]);
    rig.type_text("draft");
    tab_to(&mut rig, DISMISS);
    // The prompt has no model to send to, and would say so here.
    rig.app_mut().status = "untouched".to_string();
    let enter = |pressed, repeat| Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed,
        repeat,
        modifiers: Modifiers::NONE,
    };
    rig.harness.event(enter(true, false));
    for _ in 0..6 {
        rig.steps(1);
        rig.harness.event(enter(true, true));
    }
    rig.harness.event(enter(false, false));
    rig.steps(5);
    assert_eq!(job(&rig).as_deref(), Some("second"));
    assert_eq!(rig.app().status, "untouched", "nothing is sent");
    assert_eq!(draft(&rig, &b), "draft");
    let field = prompt_id(&rig.harness.ctx);
    let focused = rig.harness.ctx.memory(|m| m.focused());
    assert_eq!(focused, Some(field), "not the button that is gone");
    rig.type_text("ed");
    assert_eq!(draft(&rig, &b), "drafted", "the prompt has the keyboard");
}

/// What the notice is drawn from here: the App, and whether another snackbar is shown.
type Alone = egui_kittest::Harness<'static, (App, bool)>;

/// The notice without the window around it, of a run for each of the jobs `first` and
/// `second`. Several of its frames fit into the time in which it takes no click.
fn alone() -> (tokio::runtime::Runtime, support::ScratchGlobalConfig, Alone) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let config = support::scratch_global_config("{}");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        for (job, since) in ["first", "second"].into_iter().zip(1..) {
            let folder = Path::new("/projects/parcels");
            store_waiting(&app, job, &format!("run-{job}"), folder, since);
        }
        app.read_session_map(Instant::now());
        let processor = std::sync::Arc::clone(&app.session_processor);
        let deadline = Instant::now() + Duration::from_secs(30);
        while !app.has_read_job_approvals() {
            assert!(Instant::now() < deadline, "never read");
            std::thread::sleep(Duration::from_millis(5));
            runtime.block_on(app.housekeeping(&processor));
        }
        app
    };
    let harness = egui_kittest::Harness::builder()
        .with_size(vec2(800.0, 600.0))
        .with_step_dt(0.05)
        .build_ui_state(
            |ui, (app, has_notice): &mut (App, bool)| {
                show(ui.ctx(), app, *has_notice);
            },
            (app, false),
        );
    (runtime, config, harness)
}

/// Whether the buttons of the notice can be pressed.
fn takes_clicks(harness: &Alone) -> bool {
    let enabled = [SHOW_RUN, DISMISS].map(|label| {
        let button = harness.get_by_role_and_label(Role::Button, label);
        !button.accesskit_node().is_disabled()
    });
    assert_eq!(enabled[0], enabled[1]);
    enabled[0]
}

/// The other presses of a double or triple click were meant for the notice before.
#[test]
fn a_notice_that_has_just_come_up_takes_no_click() {
    let (_runtime, _config, mut harness) = alone();
    harness.run_steps(15);
    let button = harness.get_by_role_and_label(Role::Button, DISMISS);
    let place = button.rect().center();
    let click = |harness: &mut Alone, frames: usize| {
        let press = |pressed| Event::PointerButton {
            pos: place,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        // In one frame, as the harness would give every event its own.
        let events = [Event::PointerMoved(place), press(true), press(false)];
        harness.input_mut().events.extend(events);
        harness.run_steps(frames);
        let (app, _) = harness.state();
        let runs = app.storage.waiting_job_approvals().expect("read").len();
        assert_eq!(runs, 2, "nothing is answered");
        app.job_notice().map(|it| it.job.clone())
    };
    for _ in 0..6 {
        assert_eq!(click(&mut harness, 1).as_deref(), Some("second"));
    }
    assert!(!takes_clicks(&harness), "it shows that it takes none");
    assert_eq!(click(&mut harness, 15).as_deref(), Some("second"));
    assert!(takes_clicks(&harness));
    assert_eq!(click(&mut harness, 1), None);
}

/// The person has seen it before, and nothing new is under the pointer.
#[test]
fn a_notice_that_comes_back_takes_clicks_at_once() {
    let (_runtime, _config, mut harness) = alone();
    // Past the frames in which it fades in, which come by themselves.
    harness.run_steps(6);
    assert!(!takes_clicks(&harness));
    let output = &harness.output().viewport_output[&ViewportId::ROOT];
    let wait = output.repaint_delay;
    assert!(
        wait <= Duration::from_millis(500),
        "nothing wakes it: {wait:?}"
    );
    harness.run_steps(15);
    assert!(takes_clicks(&harness));
    harness.state_mut().1 = true;
    harness.run_steps(3);
    let hidden = harness.query_by_role_and_label(Role::Status, NOTICE_LABEL);
    assert!(hidden.is_none());
    harness.state_mut().1 = false;
    harness.run_steps(2);
    assert!(takes_clicks(&harness));

    // Not one that came up in the meantime.
    harness.state_mut().1 = true;
    harness.run_steps(3);
    harness.state_mut().0.dismiss_job_notice();
    harness.state_mut().1 = false;
    harness.run_steps(3);
    assert!(!takes_clicks(&harness));
}

/// What the Workflow tab says about the run of a job in `folder`.
fn job_line(folder: &str) -> String {
    format!("A job started this run. It works in {folder}, by the rules of that folder.")
}

/// Its rules hold, and the notice that named it is gone by then.
#[test]
fn the_tab_names_the_folder_of_a_jobs_run() {
    let (mut rig, _) = rig_with(["first", "second"]);
    let other = rig.dir.path().join("another-project");
    let line = job_line(&other.display().to_string());
    click(&mut rig, SHOW_RUN);
    assert_in_tab(&mut rig, "run-first");
    rig.harness.get_by_label(&line);

    // The run picker leads there without any notice.
    let own = rig.app().cwd_path.clone();
    store_waiting(&rig.app(), "own", "run-own", &own, 3);
    rig.act(|app| app.refresh_workflow_pane());
    rig.act(|app| app.go_to_workflow_run("run-own"));
    rig.steps(3);
    assert_in_tab(&mut rig, "run-own");
    let own = job_line(&own.display().to_string());
    rig.harness.get_by_label(&own);
    assert!(rig.harness.query_by_label(&line).is_none());
    let picker = rig.harness.get_by_role_and_label(Role::ComboBox, RUN_LABEL);
    picker.click();
    rig.steps(3);
    let options = rig.harness.query_all_by_role(Role::MenuItem);
    let option = options.last().expect("the runs");
    option.click();
    rig.steps(3);
    let picked = rig.app().workflow_pane.selected_run.clone();
    let picked = picked.expect("a run");
    assert_ne!(picked, "run-own");
    assert_in_tab(&mut rig, &picked);
    rig.harness.get_by_label(&line);

    let window = rig.tear_off_workflow();
    assert!(rig.windows.has_label(viewport_id(&window), &line));
}

#[test]
fn the_folder_can_be_read_to_its_end_in_a_narrow_window() {
    for folder in ["a-long-folder/".repeat(12), "x".repeat(250)] {
        let mut rig = rig();
        open_sessions(&mut rig, ["a"]);
        let folder = Path::new("/projects").join(format!("{folder}the-end"));
        store_waiting(&rig.app(), "nightly", "run-nightly", &folder, 1);
        rig.harness.set_size(vec2(640.0, 420.0));
        look(&mut rig);
        click(&mut rig, SHOW_RUN);
        rig.step_until("the run is read", |app| app.workflow_pane.run.is_some());
        let line = job_line(&folder.display().to_string());
        let place = |rig: &Rig| rig.harness.get_by_label(&line).rect();
        let picker = rect(&rig, Role::ComboBox, RUN_LABEL);
        let first = place(&rig);
        assert!(first.left() >= picker.left() - 1.0, "{first}");
        assert!(first.right() <= 640.0, "{first} is cut off");
        assert!(first.height() > 40.0, "{first} is not wrapped");
        // Its last row can be scrolled into the pane.
        rig.harness.get_by_label(&line).scroll_to_me();
        rig.steps(5);
        rig.harness.event(Event::PointerMoved(picker.center()));
        for _ in 0..40 {
            if place(&rig).bottom() <= 420.0 {
                break;
            }
            rig.harness.event(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -20.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            });
            rig.steps(1);
        }
        assert!(place(&rig).bottom() <= 420.0, "{}", place(&rig));
    }
}

/// A folder that looks like another one, or adds a line, must not pass for it.
#[test]
fn hidden_characters_of_the_folder_are_written_out_in_the_tab() {
    let mut rig = rig();
    open_sessions(&mut rig, ["a"]);
    let folder = Path::new("/projects/a\u{202e}b\nc");
    let shown = "/projects/a\\u{202e}b\\u{a}c";
    store_waiting(&rig.app(), "nightly", "run-nightly", folder, 1);
    let run = NewWorkflowRun {
        id: "by-hand".to_string(),
        name: "flow".to_string(),
        source: "{}".to_string(),
        inputs_json: "{}".to_string(),
        blueprints_json: None,
        working_dir: folder.display().to_string(),
        run_session_id: "session-by-hand".to_string(),
        starter_session_id: None,
    };
    let stored = rig.app().storage.insert_workflow_run(&run, "w", 1);
    stored.expect("run");
    let viewed = format!("This run belongs to {shown}. It can only be viewed here.");
    for (run, line) in [("run-nightly", job_line(shown)), ("by-hand", viewed)] {
        rig.act(|app| app.go_to_workflow_run(run));
        rig.steps(3);
        rig.step_until("the run is read", |app| {
            let shown = app.workflow_pane.run.as_ref();
            shown.is_some_and(|it| it.report.run.id == run)
        });
        rig.harness.get_by_label(&line);
    }
}

#[test]
fn every_control_has_a_name() {
    let (rig, _) = rig_with(["nightly"]);
    let notice = rect(&rig, Role::Status, NOTICE_LABEL);
    let buttons = rig.harness.query_all_by_role(Role::Button);
    let names: Vec<_> = buttons
        .filter(|button| notice.contains_rect(button.rect()))
        .map(|button| button.accesskit_node().label())
        .collect();
    // There is nothing here that answers the approval.
    let expected = [SHOW_RUN, DISMISS].map(|name| Some(name.to_string()));
    assert_eq!(names, expected);
}

#[test]
fn a_long_folder_name_stays_inside_a_narrow_window() {
    for folder in [
        "a-long-folder/".repeat(20),
        "x".repeat(250),
        "y/".repeat(1500),
    ] {
        let mut rig = rig();
        open_sessions(&mut rig, ["a"]);
        let folder = Path::new("/projects").join(folder);
        store_waiting(&rig.app(), "nightly", "run-nightly", &folder, 1);
        // The smallest that the window can be made.
        let size = vec2(640.0, 420.0);
        rig.harness.set_size(size);
        look(&mut rig);
        let window = Rect::from_min_size(egui::Pos2::ZERO, size);
        let notice = rect(&rig, Role::Status, NOTICE_LABEL);
        assert!(window.contains_rect(notice), "{notice}");
        for label in [SHOW_RUN, DISMISS] {
            let button = rect(&rig, Role::Button, label);
            assert!(notice.contains_rect(button), "{label}: {button}");
        }
        let line = rig.harness.get_by_label_contains("Job `nightly` waits");
        let name = line.accesskit_node().value().expect("a name");
        assert!(name.ends_with(&folder.display().to_string()), "all of it");
        assert!(notice.contains_rect(line.rect()));
        let field = rig.harness.ctx.read_response(prompt_id(&rig.harness.ctx));
        let field = field.expect("the prompt").rect;
        assert!(!notice.intersects(field), "{notice} over {field}");
    }
}

#[test]
fn it_covers_neither_the_prompt_nor_another_snackbar() {
    let (mut rig, _) = rig_with(["nightly"]);
    let field = rig.harness.ctx.read_response(prompt_id(&rig.harness.ctx));
    let field = field.expect("the prompt").rect;
    let notice = rect(&rig, Role::Status, NOTICE_LABEL);
    assert!(notice.bottom() <= field.top(), "{notice} over {field}");

    rig.app_mut().research_alert = Some(ResearchAlert {
        name: "topic".to_string(),
        changed: 2,
        changes_path: None,
        summary: None,
        directory: None,
    });
    rig.steps(3);
    assert!(has(&rig, Role::Status, ALERT_LABEL));
    assert!(!is_shown(&rig), "one at a time");
    rig.app_mut().research_alert = None;
    rig.steps(3);
    assert!(is_shown(&rig), "it comes after that");
}

/// `Show run` does nothing while a dialog waits, so it is not offered then.
#[test]
fn it_waits_behind_a_dialog_and_a_menu_of_the_prompt() {
    let (mut rig, [_, b]) = rig_with(["nightly"]);
    rig.app_mut().show_shortcuts = true;
    rig.steps(3);
    assert!(!is_shown(&rig));
    rig.app_mut().show_shortcuts = false;
    rig.steps(3);
    assert!(is_shown(&rig));
    rig.type_text("/");
    assert!(rig.app().slash_menu.is_some());
    assert!(!is_shown(&rig), "the menu is in its place");
    rig.press_with(Modifiers::NONE, Key::Backspace);
    assert_eq!(draft(&rig, &b), "");
    rig.steps(3);
    assert!(is_shown(&rig));
}

/// An answer in a shell sends the window nothing.
#[test]
fn it_goes_when_it_was_answered_elsewhere() {
    let (mut rig, [_, b]) = rig_with(["nightly"]);
    tab_to(&mut rig, SHOW_RUN);
    let now = chrono::Utc::now().timestamp_millis();
    let storage = std::sync::Arc::clone(&rig.app().storage);
    let decided = storage.decide_workflow_step("run-nightly", "accept", None, "approved", "", now);
    decided.expect("decide");
    look(&mut rig);
    assert_eq!(job(&rig), None);
    assert!(!is_shown(&rig));
    rig.type_text("typed");
    assert_eq!(draft(&rig, &b), "typed", "the prompt has the keyboard");
}

/// Names come from files: one could look like another, or add a line.
#[test]
fn hidden_characters_of_names_are_written_out() {
    let mut rig = rig();
    open_sessions(&mut rig, ["a"]);
    let folder = Path::new("/projects/a\u{202e}b\nc");
    store_waiting(&rig.app(), "nightly", "run-nightly", folder, 1);
    look(&mut rig);
    let line = "Job `nightly` waits for approval: step `accept` in \
                /projects/a\\u{202e}b\\u{a}c";
    rig.harness.get_by_label(line);
}

/// It is read and drawn although nobody touches the window.
#[test]
fn it_comes_up_in_an_idle_window() {
    let mut rig = rig();
    open_sessions(&mut rig, ["a"]);
    let folder = rig.dir.path().join("another-project");
    store_waiting(&rig.app(), "nightly", "run-nightly", &folder, 1);
    let event = codemason_agent::event::Event::JobApprovalWaiting {
        job: "app:nightly".to_string(),
        workflow: "flow".to_string(),
        run_id: "run-nightly".to_string(),
        step: "accept".to_string(),
        attempt: 1,
        folder: folder.display().to_string(),
        kind: codemason_types::WaitKind::Approval,
    };
    rig.agent.send(event).expect("the window listens");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !is_shown(&rig) {
        assert!(Instant::now() < deadline, "never shown");
        std::thread::sleep(Duration::from_millis(5));
        rig.steps(1);
    }
}
