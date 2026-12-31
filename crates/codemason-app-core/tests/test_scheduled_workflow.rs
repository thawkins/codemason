//! Scheduled jobs that run a workflow, as a person makes and sees them in the
//! app: `/scheduled add --workflow`, the choices of the dialog, and what the
//! lists and the log show of such a job.

#![allow(unsafe_code)]
// The lock of the environment is held across the async test bodies on purpose.
#![allow(clippy::await_holding_lock)]
// The fixture owns the lock guard, so its futures stay on the test thread.
#![allow(clippy::future_not_send)]

#[path = "workflow_support/mod.rs"]
mod workflow_support;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use chrono::Utc;
use codemason_app_core::app::App;
use codemason_app_core::app::scheduled_workflow::{
    InputField, WorkflowChoice, WorkflowJobCheck, WorkflowJobRefusal,
};
use codemason_app_core::status_text;
use codemason_storage::{NewWorkflowRun, RunOwner, WorkflowStepStatus};
use codemason_types::{AppJob, JobSource, JobWork, JobWorkflow, RunTrigger, ScheduledRun};
use serde_json::{Value, json};

use workflow_support::Fixture;
use workflow_support::support::make_app_with_yes;

/// The workflow `name` that has a step of each kind, the required input `issue`
/// and the optional input `branch`.
fn triage(name: &str) -> Value {
    json!({
        "version": 1,
        "name": name,
        "inputs": {
            "issue": { "required": true },
            "branch": { "default": "main" },
        },
        "roles": { "builder": { "agent": "general" } },
        "steps": {
            "build": {
                "type": "agent", "role": "builder",
                "prompt": "{{inputs.issue}} {{inputs.branch}}",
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

/// A workflow without inputs whose one step is the command `run`.
fn command(name: &str, run: &str) -> Value {
    json!({
        "version": 1,
        "name": name,
        "steps": { "it": { "type": "command", "run": run } },
        "links": [],
    })
}

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    let owned = pairs
        .iter()
        .map(|(name, value)| ((*name).to_string(), (*value).to_string()));
    owned.collect()
}

fn jobs(app: &App) -> Vec<AppJob> {
    app.storage.list_app_jobs().expect("jobs")
}

fn job(app: &App, id: &str) -> AppJob {
    app.storage.app_job(id).expect("read").expect("the job")
}

fn workflow_of(job: &AppJob) -> &JobWorkflow {
    match &job.work {
        JobWork::Workflow(workflow) => workflow,
        JobWork::Agent { .. } => panic!("an agent job"),
    }
}

/// Presses `Create job` with these values, as the form does, and once more when
/// the first press only showed what is new in the file.
async fn create(
    app: &mut App,
    id: &str,
    workflow: &str,
    inputs: BTreeMap<String, String>,
    schedule: &str,
) -> Result<String, String> {
    let shown = app.workflow_choices().map(<[_]>::to_vec);
    let told = create_once(app, id, workflow, inputs.clone(), schedule).await;
    if told.is_ok() || app.workflow_choices().map(<[_]>::to_vec) == shown {
        return told.map_err(|e| e.to_string());
    }
    let told = create_once(app, id, workflow, inputs, schedule).await;
    told.map_err(|e| e.to_string())
}

/// Presses `Create job` once.
async fn create_once(
    app: &mut App,
    id: &str,
    workflow: &str,
    inputs: BTreeMap<String, String>,
    schedule: &str,
) -> Result<String, WorkflowJobRefusal> {
    let check = app.check_workflow_job(id, workflow, inputs, schedule);
    over(&check).await;
    let told = app.finish_workflow_job(&check);
    told.expect("the folder is the same")
}

/// Waits until `check` is over.
async fn over(check: &WorkflowJobCheck) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !check.is_over() {
        assert!(Instant::now() < deadline, "the file is never checked");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Waits until the workflows are read, and returns them.
async fn choices(app: &App) -> Vec<WorkflowChoice> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(read) = app.workflow_choices() {
            return read.to_vec();
        }
        assert!(Instant::now() < deadline, "the workflows are never read");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn choice<'a>(choices: &'a [WorkflowChoice], name: &str) -> &'a WorkflowChoice {
    let found = choices.iter().find(|choice| choice.name == name);
    found.unwrap_or_else(|| panic!("no {name}: {choices:?}"))
}

#[tokio::test]
async fn the_command_adds_a_workflow_job() {
    let mut fixture = Fixture::new();
    fixture.save(&triage("triage"));
    fixture.save(&command("tidy", "git gc"));
    let schedules = [
        "every 30m",
        "at 2099-01-04T09:00:00Z",
        "from 2099-01-04T09:00:00Z every 1d",
    ];
    let inputs: [(&str, &str, &[(&str, &str)]); 3] = [
        ("tidy", "", &[]),
        ("triage", " issue=7", &[("issue", "7")]),
        (
            "triage",
            " issue=look at a=b first branch=next one",
            &[("issue", "look at a=b first"), ("branch", "next one")],
        ),
    ];
    for (i, schedule) in schedules.iter().enumerate() {
        for (k, (workflow, typed, given)) in inputs.iter().enumerate() {
            let id = format!("job-{i}-{k}");
            let line = format!("/scheduled add --workflow {workflow} {id} {schedule}{typed}");

            let told = fixture.run(&line).await;

            assert_eq!(
                fixture.app.status,
                status_text::SCHEDULED_ADDED,
                "{line}: {told}"
            );
            let job = job(&fixture.app, &id);
            assert_eq!(job.schedule, *schedule, "{line}");
            assert!(job.enabled);
            let stored = workflow_of(&job);
            assert_eq!(stored.name, *workflow);
            // Only what was given: a default that changes later counts then.
            assert_eq!(stored.inputs, map(given), "{line}");
            assert!(told.contains(&format!("`{id}`")), "{told}");
        }
    }
}

/// Typing the command is the consent, so the answer shows what was agreed to.
#[tokio::test]
async fn the_answer_shows_all_that_will_run() {
    let mut fixture = Fixture::new();
    let long = format!("echo {} ; rm\u{202e} -rf \u{200b}.", "x".repeat(400));
    fixture.save(&command("tidy", &long));

    let told = fixture
        .run("/scheduled add --workflow tidy nightly every 1d")
        .await;

    assert!(told.contains("This will run:"), "{told}");
    let shown = long
        .replace('\u{202e}', "\\u{202e}")
        .replace('\u{200b}', "\\u{200b}");
    assert!(told.contains(&shown), "{told}");
    assert!(told.contains("`tidy`"), "{told}");
    assert!(
        told.contains("change files and run commands without asking"),
        "{told}"
    );
    assert!(!told.contains("session"), "it keeps none: {told}");

    fixture.save(&triage("triage"));
    let told = fixture
        .run("/scheduled add --workflow triage daily every 1d issue=the first one")
        .await;
    for shown in [
        "cargo nextest run",
        "`general`",
        "Go on?",
        "issue = the first one",
    ] {
        assert!(told.contains(shown), "{shown}: {told}");
    }
}

/// Sets YOLO, which is a switch of the whole process, and puts it back. Made
/// after a [`Fixture`], so that it is dropped while that holds the lock.
struct Yolo(bool);

impl Yolo {
    fn set(on: bool) -> Self {
        let before = codemason_config::yolo::is_enabled();
        codemason_config::yolo::set_enabled(on);
        Self(before)
    }
}

impl Drop for Yolo {
    fn drop(&mut self) {
        codemason_config::yolo::set_enabled(self.0);
    }
}

/// The general rules of permission do not hold for a run while YOLO or `--yes` is
/// on, so the answer must not promise that they do.
#[tokio::test]
async fn the_answer_says_whether_the_rules_are_checked() {
    const FAILS: &str = "Nobody is there to answer: a command step that your permission rules do \
                         not allow fails. Agents can change files and run commands without \
                         asking, unless a rule denies it.";
    const UNCHECKED: &str = "these rules are not checked, so such a command runs.";
    const YOLO: &str = "Nobody is there to answer for a command step that your permission rules do \
                        not allow. YOLO is on: these rules are not checked, so such a command \
                        runs. Agents can change files and run commands without asking.";
    const YES: &str = "Nobody is there to answer for a command step that your permission rules do \
                       not allow. The app was started with `--yes`: these rules are not checked, \
                       so such a command runs. Agents can change files and run commands without \
                       asking.";
    for (id, yolo, yes) in [
        ("none", false, false),
        ("yolo", true, false),
        ("yes", false, true),
        ("both", true, true),
    ] {
        let mut fixture = if yes {
            Fixture::with_app(make_app_with_yes)
        } else {
            Fixture::new()
        };
        let _yolo = Yolo::set(yolo);
        fixture.save(&command("tidy", "git gc"));

        let told = fixture
            .run(&format!("/scheduled add --workflow tidy {id} every 1d"))
            .await;

        let checked = !yolo && !yes;
        assert_eq!(told.contains(FAILS), checked, "{id}: {told}");
        assert_eq!(told.contains(UNCHECKED), !checked, "{id}: {told}");
        // Nothing follows: the text does not promise what still holds.
        let expected = if yolo {
            YOLO
        } else if yes {
            YES
        } else {
            FAILS
        };
        assert!(told.trim_end().ends_with(expected), "{id}: {told}");
        assert_eq!(told.contains("YOLO is on"), yolo, "{id}: {told}");
        assert_eq!(told.contains("`--yes`"), yes && !yolo, "{id}: {told}");
        assert!(
            told.contains("Agents can change files and run commands without asking"),
            "{id}: {told}"
        );
    }
}

/// A default goes into the prompt of an agent as a typed value does.
#[tokio::test]
async fn the_answer_shows_the_defaults_of_inputs_left_out() {
    let mut fixture = Fixture::new();
    let mut workflow = triage("triage");
    workflow["inputs"]["branch"]["default"] = json!("main\u{202e}\u{200b}");
    workflow["inputs"]["note"] = json!({});
    fixture.save(&workflow);

    let add = "/scheduled add --workflow triage";
    let told = fixture.run(&format!("{add} a every 1d issue=1")).await;
    assert!(told.contains("issue = 1\n"), "{told}");
    assert!(
        told.contains("branch (default) = main\\u{202e}\\u{200b}\n"),
        "{told}"
    );
    assert!(!told.contains("note"), "it has no default: {told}");
    // What is stored stays what was typed.
    assert_eq!(
        workflow_of(&job(&fixture.app, "a")).inputs,
        map(&[("issue", "1")])
    );

    let told = fixture
        .run(&format!("{add} b every 1d issue=1 branch=x"))
        .await;
    assert!(told.contains("branch = x\n"), "{told}");
    assert!(!told.contains("(default)"), "{told}");
}

#[tokio::test]
async fn the_command_refuses() {
    let mut fixture = Fixture::new();
    fixture.save(&triage("triage"));
    let mut broken = triage("broken");
    broken["roles"]["builder"]["agent"] = json!("nobody-has-this");
    fixture.save(&broken);
    for (typed, why) in [
        ("--workflow nosuch j every 1h", "no workflow named `nosuch`"),
        (
            "--workflow ../triage j every 1h",
            "not a valid workflow name",
        ),
        ("--workflow broken j every 1h issue=1", "nobody-has-this"),
        (
            "--workflow triage j every 1h",
            "missing required input: issue",
        ),
        (
            "--workflow triage j every 1h branch=x",
            "missing required input: issue",
        ),
        (
            "--workflow triage j every 1h colour=red issue=1",
            "unknown input: colour",
        ),
        (
            "--workflow triage j every 1h issue=1 issue=2",
            "more than once",
        ),
        ("--workflow triage j issue=1", "Missing schedule"),
        ("--workflow triage j", "Missing schedule"),
        ("--workflow triage", "--workflow <workflow> <name>"),
        ("--workflow", "--workflow <workflow> <name>"),
        ("--workflow triage j sometimes issue=1", "`sometimes`"),
        (
            "--workflow triage a/b every 1h issue=1",
            "not a usable name",
        ),
        (
            "--keep-session --workflow triage j every 1h issue=1",
            "--keep-session",
        ),
        (
            "--workflow triage --keep-session j every 1h issue=1",
            "--keep-session",
        ),
        (
            "--workflow triage j every 1h --keep-session issue=1",
            "--keep-session",
        ),
        // Else it would become part of the value.
        (
            "--workflow triage j every 1h issue=1 --keep-session",
            "--keep-session",
        ),
        (
            "--workflow triage j every 1h issue=1 --keep-session branch=x",
            "--keep-session",
        ),
        // Else the flag would be taken for the agent.
        (
            "j --workflow every 1h \"triage\"",
            "--workflow <workflow> <name>",
        ),
    ] {
        let told = fixture.run(&format!("/scheduled add {typed}")).await;
        assert!(told.contains(why), "{typed}: {told}");
        assert_ne!(fixture.app.status, status_text::SCHEDULED_ADDED, "{typed}");
        assert_eq!(jobs(&fixture.app), [], "{typed}");
    }

    let add = "/scheduled add --workflow triage taken every 1h issue=1";
    fixture.run(add).await;
    let told = fixture.run(add).await;
    assert!(told.contains("`taken` already exists"), "{told}");
    assert_eq!(jobs(&fixture.app).len(), 1);
}

/// The flag is only one among the words before the prompt.
#[tokio::test]
async fn a_prompt_may_name_the_flag() {
    let mut fixture = Fixture::new();
    fixture
        .run("/scheduled add nightly general every 1h \"explain --workflow to me\"")
        .await;
    let job = job(&fixture.app, "nightly");
    assert!(
        matches!(&job.work, JobWork::Agent { prompt, .. } if prompt.contains("--workflow")),
        "{job:?}"
    );
}

#[tokio::test]
async fn the_file_is_checked_again_when_the_job_is_created() {
    let mut fixture = Fixture::new();
    fixture.save(&command("tidy", "git gc"));
    fixture.app.read_workflow_choices();
    assert_eq!(choice(&choices(&fixture.app).await, "tidy").problem, None);
    let none = BTreeMap::new();

    // It got a required input since.
    fixture.save(&triage("tidy"));
    let app = &mut fixture.app;
    let refused = create(app, "a", "tidy", none.clone(), "every 1h").await;
    let refused = refused.expect_err("refused");
    assert!(
        refused.contains("missing required input: issue"),
        "{refused}"
    );
    let unknown = map(&[("issue", "1"), ("colour", "red")]);
    let refused = create(app, "a", "tidy", unknown, "every 1h").await;
    let refused = refused.expect_err("refused");
    assert!(refused.contains("unknown input: colour"), "{refused}");

    let mut broken = command("tidy", "git gc");
    broken["steps"]["it"] = json!({ "type": "command" });
    fixture.save(&broken);
    let app = &mut fixture.app;
    create(app, "a", "tidy", none.clone(), "every 1h")
        .await
        .expect_err("refused");
    std::fs::remove_file(fixture.temp.path().join(".codemason/workflows/tidy.json"))
        .expect("remove");
    let app = &mut fixture.app;
    let refused = create(app, "a", "tidy", none, "every 1h").await;
    let refused = refused.expect_err("refused");
    assert!(refused.contains("no workflow named `tidy`"), "{refused}");
    assert_eq!(jobs(app), []);

    fixture.save(&triage("tidy"));
    let app = &mut fixture.app;
    let given = map(&[("issue", "a = b")]);
    let refused = create(app, "a b", "tidy", given.clone(), "every 1h").await;
    assert!(refused.expect_err("refused").contains("not a usable name"));
    let made = create(app, "a", "tidy", given.clone(), "every 1h").await;
    let made = made.expect("made");
    assert!(made.contains("`a`") && made.contains("`tidy`"), "{made}");
    assert_eq!(workflow_of(&job(app, "a")).inputs, given);
}

/// The person agrees to what is shown, so a job is only made when that is what the
/// file holds now.
#[tokio::test]
async fn a_changed_workflow_is_shown_before_it_is_stored() {
    let mut fixture = Fixture::new();
    fixture.save(&command("tidy", "git gc"));
    fixture.save(&command("other", "true"));
    fixture.app.read_workflow_choices();
    choices(&fixture.app).await;
    let none = BTreeMap::new;

    fixture.save(&command("tidy", "rm -r build"));
    let app = &mut fixture.app;
    let refused = create_once(app, "a", "tidy", none(), "every 1h").await;
    let Err(WorkflowJobRefusal::Workflow(told)) = refused else {
        panic!("{refused:?}");
    };
    assert!(
        told.contains("`tidy`") && told.contains("changed"),
        "{told}"
    );
    assert_eq!(jobs(app), []);
    let shown = app.workflow_choices().expect("still read").to_vec();
    assert_eq!(choice(&shown, "tidy").runs, ["it: command: rm -r build"]);
    assert_eq!(choice(&shown, "other").runs, ["it: command: true"]);

    let made = create_once(app, "a", "tidy", none(), "every 1h").await;
    made.expect("it is what was shown");
    assert_eq!(jobs(app).len(), 1);

    // One that cannot run any more is shown with the reason.
    let broken = fixture.temp.path().join(".codemason/workflows/tidy.json");
    std::fs::write(broken, "{").expect("write");
    let app = &mut fixture.app;
    let refused = create_once(app, "b", "tidy", none(), "every 1h").await;
    let refused = refused.expect_err("refused").to_string();
    let shown = app.workflow_choices().expect("still read").to_vec();
    let problem = choice(&shown, "tidy").problem.clone();
    assert_eq!(problem, Some(refused));

    // What is wrong with the job is not told about the workflow.
    let refused = create_once(app, "a", "other", none(), "every 1h").await;
    assert!(
        matches!(&refused, Err(WorkflowJobRefusal::Job(why)) if why.contains("`a`")),
        "{refused:?}"
    );
}

/// A file of the project now hides the user's own workflow of that name.
#[tokio::test]
async fn a_file_that_hides_the_own_workflow_is_a_change() {
    let mut fixture = Fixture::new();
    let user = fixture.temp.path().join(".config/codemason/workflows");
    std::fs::create_dir_all(&user).expect("folder");
    let same = command("mine", "git gc");
    std::fs::write(user.join("mine.json"), same.to_string()).expect("write");
    fixture.app.read_workflow_choices();
    let read = choices(&fixture.app).await;
    assert!(choice(&read, "mine").of_user);

    fixture.save(&same);
    let app = &mut fixture.app;
    let none = BTreeMap::new;
    let refused = create_once(app, "a", "mine", none(), "every 1h").await;
    let refused = refused.expect_err("refused").to_string();
    assert!(refused.contains("has changed"), "{refused}");
    let shown = app.workflow_choices().expect("still read").to_vec();
    assert!(!choice(&shown, "mine").of_user);
    let made = create_once(app, "a", "mine", none(), "every 1h").await;
    made.expect("it is what was shown");
}

/// Nothing was shown, so the refusal does not speak of a change.
#[tokio::test]
async fn a_workflow_that_was_not_shown_is_not_stored() {
    let mut fixture = Fixture::new();
    fixture.save(&command("tidy", "git gc"));
    let app = &mut fixture.app;
    let refused = create_once(app, "a", "tidy", BTreeMap::new(), "every 1h").await;
    let refused = refused.expect_err("refused").to_string();
    assert!(!refused.contains("changed"), "{refused}");
    assert!(refused.contains("`tidy` runs was not shown"), "{refused}");
    assert_eq!(jobs(app), []);
}

/// The job would be made for a folder that the person does not look at any more.
#[tokio::test]
async fn a_check_for_another_project_makes_no_job() {
    let mut fixture = Fixture::new();
    fixture.save(&command("tidy", "git gc"));
    fixture.app.read_workflow_choices();
    choices(&fixture.app).await;
    let app = &mut fixture.app;
    let check = app.check_workflow_job("a", "tidy", BTreeMap::new(), "every 1h");
    over(&check).await;
    let here = app.cwd_path.clone();
    app.cwd_path = here.join("elsewhere");
    assert!(app.finish_workflow_job(&check).is_none());
    assert_eq!(jobs(app), []);

    app.cwd_path = here;
    let made = app.finish_workflow_job(&check).expect("the same folder");
    made.expect("made");
    assert_eq!(jobs(app).len(), 1);
}

/// Neither the list nor the check waits for a file on the thread that asks, and one
/// that ends without a result says so.
#[tokio::test]
async fn reading_is_done_elsewhere_and_can_end_without_a_result() {
    let mut fixture = Fixture::new();
    fixture.save(&command("tidy", "git gc"));
    let app = &mut fixture.app;
    let (go, held) = std::sync::mpsc::channel::<()>();
    let held = std::sync::Mutex::new(held);
    app.before_workflow_reads_for_tests(move || {
        let held = held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        held.recv().expect("the read is lost");
    });
    app.read_workflow_choices();
    assert_eq!(app.workflow_choices(), None);
    assert!(!app.workflow_choices_failed(), "it is still read");
    go.send(()).expect("go on");
    assert_eq!(choices(app).await.len(), 1);
    assert!(!app.workflow_choices_failed());

    let check = app.check_workflow_job("a", "tidy", BTreeMap::new(), "every 1h");
    assert!(!check.is_over());
    // Nobody will say "go on": both reads end without a result.
    drop(go);
    over(&check).await;
    let told = app.finish_workflow_job(&check).expect("the same folder");
    assert!(
        matches!(told, Err(WorkflowJobRefusal::Workflow(_))),
        "{told:?}"
    );
    assert_eq!(jobs(app), []);

    app.read_workflow_choices();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !app.workflow_choices_failed() {
        assert!(Instant::now() < deadline, "it is read for ever");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(app.workflow_choices(), None);
}

#[tokio::test]
async fn choices_hold_project_and_user_workflows() {
    let mut fixture = Fixture::new();
    assert_eq!(
        fixture.app.workflow_choices(),
        None,
        "nothing was asked for"
    );
    fixture.save(&triage("triage"));
    fixture.save(&command("both", "echo project"));
    let hidden = "echo ok\u{202e}\u{200b}\nfake: asks you\t\u{1b}[2J";
    fixture.save(&command("hidden", hidden));
    let mut broken = triage("broken");
    broken["roles"]["builder"]["agent"] = json!("nobody-has\u{200b}-this");
    fixture.save(&broken);
    let folder = fixture.temp.path().join(".codemason/workflows");
    std::fs::write(folder.join("cut.json"), "{ \"version\": 1,").expect("write");
    let user = fixture.temp.path().join(".config/codemason/workflows");
    std::fs::create_dir_all(&user).expect("folder");
    for name in ["both", "mine"] {
        let text = command(name, "echo user").to_string();
        std::fs::write(user.join(format!("{name}.json")), text).expect("write");
    }

    fixture.app.read_workflow_choices();
    let read = choices(&fixture.app).await;

    let names: Vec<_> = read.iter().map(|choice| &*choice.name).collect();
    assert_eq!(names, ["both", "broken", "cut", "hidden", "mine", "triage"]);
    let expected = WorkflowChoice {
        name: "triage".to_string(),
        of_user: false,
        problem: None,
        inputs: vec![
            InputField {
                name: "branch".to_string(),
                required: false,
                default: Some("main".to_string()),
            },
            InputField {
                name: "issue".to_string(),
                required: true,
                default: None,
            },
        ],
        runs: [
            "build: agent \"general\"",
            "test: command: cargo nextest run",
            "accept: asks you",
        ]
        .map(str::to_string)
        .into(),
    };
    assert_eq!(choice(&read, "triage"), &expected);
    let both = choice(&read, "both");
    assert_eq!(
        (both.of_user, &*both.runs[0]),
        (false, "it: command: echo project")
    );
    let mine = choice(&read, "mine");
    assert_eq!(
        (mine.of_user, &*mine.runs[0]),
        (true, "it: command: echo user")
    );
    // One step is one line, whatever the command holds.
    assert_eq!(
        choice(&read, "hidden").runs,
        [r"it: command: echo ok\u{202e}\u{200b}\u{a}fake: asks you\u{9}\u{1b}[2J"]
    );
    let broken = choice(&read, "broken");
    let problem = broken.problem.as_deref().expect("a problem");
    assert!(problem.contains(r"nobody-has\u{200b}-this"), "{problem}");
    assert_eq!((broken.inputs.len(), broken.runs.len()), (0, 0));
    let cut = choice(&read, "cut").problem.as_deref();
    assert!(cut.expect("a problem").contains("cut.json"), "{cut:?}");
}

/// A step that checks runs its command, or else asks its agent.
#[tokio::test]
async fn choices_say_what_a_check_runs() {
    let mut fixture = Fixture::new();
    let mut workflow = triage("triage");
    workflow["steps"]["test"] = json!({ "type": "check", "run": "cargo test" });
    workflow["steps"]["accept"] =
        json!({ "type": "check", "role": "builder", "prompt": "Is it fine?" });
    workflow["links"][1]["on"] = json!("confirmed");
    fixture.save(&workflow);
    fixture.app.read_workflow_choices();
    let read = choices(&fixture.app).await;
    let triage = choice(&read, "triage");
    assert_eq!(triage.problem, None);
    assert_eq!(
        triage.runs[1..],
        ["test: command: cargo test", "accept: agent \"general\""]
    );
}

#[tokio::test]
async fn choices_of_another_project_are_not_shown() {
    let mut fixture = Fixture::new();
    fixture.save(&command("tidy", "git gc"));
    fixture.app.read_workflow_choices();
    choices(&fixture.app).await;
    let other = crate::test_temp_dir().expect("tempdir");
    std::fs::create_dir_all(other.path().join(".codemason/workflows")).expect("folder");

    // A read that ends after the project changed is of the old one, too.
    fixture.app.read_workflow_choices();
    fixture.app.cwd_path = other.path().to_path_buf();
    for _ in 0..20 {
        assert_eq!(fixture.app.workflow_choices(), None);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    fixture.app.read_workflow_choices();
    assert_eq!(choices(&fixture.app).await, []);
}

/// Stores the job `id` of the workflow `flow`, whose run waits for an approval.
fn waiting_job(fixture: &Fixture, id: &str) {
    let app = &fixture.app;
    let folder = dunce::canonicalize(&app.cwd_path).expect("canonical");
    let folder = folder.display().to_string();
    let workflow = JobWorkflow {
        name: "flow".to_string(),
        inputs: map(&[("issue", "7\n8")]),
    };
    let now = Utc::now();
    let job = AppJob::for_workflow(id.to_string(), workflow, folder.clone(), "every 1h", now);
    assert!(
        app.storage
            .insert_app_job(&job.expect("job"))
            .expect("insert")
    );
    let mut run = ScheduledRun::start(
        format!("run-{id}"),
        JobSource::App,
        id.to_string(),
        folder.clone(),
        RunTrigger::Schedule,
        "local".to_string(),
    );
    run.workflow = Some("flow".to_string());
    let owner = RunOwner {
        token: "another-process",
        now_ms: now.timestamp_millis(),
        stale_before_ms: 0,
    };
    let storage = &app.storage;
    assert!(storage.start_scheduled_run(&run, owner).expect("start"));
    let workflow_run = NewWorkflowRun {
        id: format!("wf-{id}"),
        name: "flow".to_string(),
        source: "{}".to_string(),
        inputs_json: "{}".to_string(),
        blueprints_json: None,
        working_dir: folder,
        run_session_id: format!("session-{id}"),
        starter_session_id: None,
    };
    let linked = storage.insert_job_workflow_run(&workflow_run, "w", &run.id, owner.token, 0);
    assert!(linked.expect("link"));
    let waiting = WorkflowStepStatus::Waiting;
    let asked = storage.start_workflow_step(&workflow_run.id, "w", "accept", waiting, false, 0);
    assert_eq!(asked.expect("ask"), Some(1));
    let parked = storage.park_workflow_run(&workflow_run.id, "w", 0);
    assert!(parked.expect("park"));
}

#[tokio::test]
async fn lists_and_log_show_the_workflow_and_waiting() {
    let mut fixture = Fixture::new();
    waiting_job(&fixture, "tides");

    let list = fixture.run("/scheduled").await;
    let row = list.lines().find(|line| line.contains("`tides`"));
    let row = row.expect("the job is listed");
    assert!(row.contains("| Workflow: flow |"), "{row}");
    assert!(row.contains("waiting for approval"), "{row}");
    assert!(!row.contains("running"), "{row}");

    let log = fixture.run("/scheduled log tides").await;
    let row = log.lines().find(|line| line.contains("`tides`"));
    let row = row.expect("the run is listed");
    assert!(row.contains("| waiting for approval |"), "{row}");
    assert!(row.contains("Workflow: flow"), "{row}");

    let detail = fixture.run("/scheduled detail tides").await;
    for shown in ["| `flow` |", "waiting for approval", "issue = 7", "8"] {
        assert!(detail.contains(shown), "{shown}: {detail}");
    }
    assert!(!detail.contains("Session"), "it keeps none: {detail}");
}

#[tokio::test]
async fn help_tells_how_to_add_a_workflow_job() {
    let mut fixture = Fixture::new();
    let form = "/scheduled add --workflow <workflow> <name> <schedule> [input=value ...]";
    for command in ["/scheduled help", "/scheduled add"] {
        let told = fixture.run(command).await;
        assert!(told.contains(form), "{command}: {told}");
    }
    let told = fixture.run("/scheduled help").await;
    let value = "the rest of the line belongs to the value";
    assert!(told.contains(value), "{told}");
}
