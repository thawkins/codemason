//! Tests for a step that asks a person for information.
//!
//! As in the tests of the runner, a command is held open by a file that the test
//! creates, and tests wait for a stored state, not for a time.

use std::sync::{Arc, Mutex};

use codemason_agent::scheduled::notify::waiting_payload_for;
use codemason_agent::scheduled::run_state;
use codemason_agent::storage::Storage;
use codemason_agent::workflow::{
    Decided, DisplayStatus, PromptMode, Reply, RunEnd, RunHandle, WorkflowError, form_of, render,
};
use codemason_storage::{WaitingStep, WorkflowStepStatus};
use codemason_types::{JobSource, RunStanding, RunTrigger, ScheduledRun, WaitKind};
use serde_json::{Value, json};
use tracing_subscriber::layer::SubscriberExt;

#[path = "support/workflow_world.rs"]
mod workflow_world;
use workflow_world::*;

/// A form with a required text, `version`, and a number, `testers`.
fn form() -> Value {
    json!({
        "type": "ask",
        "message": "Release {{inputs.x}}?",
        "fields": [
            { "name": "version", "label": "Version", "type": "text", "required": true },
            { "name": "testers", "type": "number", "default": 3 },
        ],
    })
}

/// A workflow that can have forms, with the input `x`, which is `a parser`.
fn flow5(steps: Value, links: Value) -> Value {
    let mut workflow = flow(steps, links);
    workflow["version"] = json!(5);
    workflow["inputs"] = json!({ "x": { "required": true } });
    workflow
}

fn only_form() -> Value {
    flow5(json!({ "details": form() }), json!([]))
}

fn answers(pairs: &[(&str, &str)]) -> Reply {
    let pairs = pairs.iter().map(|(k, v)| ((*k).into(), (*v).into()));
    Reply::Answers(pairs.collect())
}

fn version() -> Reply {
    answers(&[("version", "1.0")])
}

async fn reply(
    w: &World,
    run: &str,
    step: Option<&str>,
    reply: Reply,
) -> Result<Decided, WorkflowError> {
    w.service
        .answer(run, step, None, reply, PromptMode::Never)
        .await
}

fn refused<T: std::fmt::Debug>(result: Result<T, WorkflowError>) -> String {
    match result {
        Err(WorkflowError::Refused(why)) => why,
        other => panic!("not refused: {other:?}"),
    }
}

fn continued(decided: Result<Decided, WorkflowError>) -> RunHandle {
    match decided {
        Ok(Decided::Continued(handle)) => handle,
        other => panic!("not continued: {other:?}"),
    }
}

/// Starts `workflow`, which has to wait, and gives the id of its run.
async fn waits(w: &World, workflow: &Value) -> String {
    let handle = w.start(workflow).await;
    let run = handle.run_id.clone();
    assert_eq!(handle.wait().await, RunEnd::Waiting);
    run
}

/// The exit and the output of the last attempt of `step`.
fn left(w: &World, run: &str, step: &str) -> (Option<String>, Option<String>) {
    let attempts = w.attempts(run, step);
    let last = attempts.last().expect("an attempt");
    (last.exit.clone(), last.output.clone())
}

fn still_waits(w: &World, run: &str, step: &str) -> bool {
    let attempts = w.attempts(run, step);
    attempts.last().expect("an attempt").status == WorkflowStepStatus::Waiting
        && left(w, run, step) == (None, None)
}

fn world_on_file(dir: &Arc<tempfile::TempDir>, replies: Vec<ScriptedReply>) -> World {
    let storage = Storage::open(&dir.path().join("runs.db")).unwrap();
    open(Arc::clone(dir), scripted(replies), Arc::new(storage), 4)
}

#[tokio::test]
async fn a_form_waits_and_its_answers_reach_the_next_prompt() {
    let w = world(vec![ScriptedReply::TextOnly("fine")]);
    let mut build = agent();
    build["prompt"] =
        json!("V=[{{steps.details.answers.version}}] T=[{{steps.details.answers.testers}}]");
    let workflow = flow5(
        json!({ "details": form(), "build": build }),
        json!([link("details", "answered", "build")]),
    );
    let run = waits(&w, &workflow).await;
    let report = w.service.status(Some(&run)).await.unwrap();
    assert_eq!(report.status, DisplayStatus::Waiting);
    assert_eq!(report.waiting.len(), 1);
    assert_eq!(report.waiting[0].step, "details");
    assert_eq!(report.waiting[0].message, "Release a parser?");

    let typed = answers(&[("version", "{{inputs.x}} 1.0")]);
    let handle = continued(reply(&w, &run, None, typed).await);
    assert_eq!(handle.wait().await, RunEnd::Completed);
    let output = r#"{"version":"{{inputs.x}} 1.0","testers":3}"#.to_string();
    assert_eq!(
        left(&w, &run, "details"),
        (Some("answered".into()), Some(output))
    );
    let asked = w.request(0);
    assert!(asked.contains("V=[{{inputs.x}} 1.0] T=[3]"), "{asked}");
}

#[tokio::test]
async fn a_condition_goes_by_an_answer() {
    for (testers, good) in [("12", true), ("9", false)] {
        let w = world(vec![]);
        let c = json!({
            "type": "condition", "value": "{{steps.details.output}}", "field": "testers",
            "compare": "at_least", "with": 10,
        });
        let steps = json!({
            "details": form(), "c": c, "good": command("echo g"), "bad": command("echo b"),
        });
        let links = json!([
            link("details", "answered", "c"),
            link("c", "yes", "good"),
            link("c", "no", "bad"),
        ]);
        let run = waits(&w, &flow5(steps, links)).await;
        let typed = answers(&[("version", "1"), ("testers", testers)]);
        let handle = continued(reply(&w, &run, None, typed).await);
        assert_eq!(handle.wait().await, RunEnd::Completed);
        assert_eq!(w.attempts(&run, "good").len(), usize::from(good));
        assert_eq!(w.attempts(&run, "bad").len(), usize::from(!good));
    }
}

#[tokio::test]
async fn declined_fails_the_run_or_follows_its_link() {
    let w = world(vec![]);
    let run = waits(&w, &only_form()).await;
    let handle = continued(reply(&w, &run, None, Reply::Decline).await);
    assert!(matches!(handle.wait().await, RunEnd::Failed { .. }));
    assert_eq!(
        left(&w, &run, "details"),
        (Some("declined".into()), Some(String::new()))
    );

    let w = world(vec![ScriptedReply::TextOnly("fine")]);
    let mut other = agent();
    other["prompt"] = json!("V=[{{steps.details.answers.version}}]");
    let workflow = flow5(
        json!({ "details": form(), "other": other }),
        json!([link("details", "declined", "other")]),
    );
    let run = waits(&w, &workflow).await;
    let handle = continued(reply(&w, &run, None, Reply::Decline).await);
    assert_eq!(handle.wait().await, RunEnd::Completed);
    let asked = w.request(0);
    assert!(asked.contains("V=[(step details was declined)]"), "{asked}");
}

#[tokio::test]
async fn a_bad_answer_stores_nothing_and_the_step_still_waits() {
    let w = world(vec![]);
    let run = waits(&w, &only_form()).await;
    let why = refused(reply(&w, &run, None, answers(&[("testers", "many")])).await);
    for part in ["version", "needs an answer", "testers", "is not a number"] {
        assert!(why.contains(part), "{part}: {why}");
    }
    assert!(!why.contains("many"), "{why}");
    assert!(still_waits(&w, &run, "details"));
    let why = refused(reply(&w, &run, None, answers(&[("version", "1"), ("nope", "2")])).await);
    assert!(why.contains("nope"), "{why}");
    assert!(still_waits(&w, &run, "details"));
    let handle = continued(reply(&w, &run, None, version()).await);
    assert_eq!(handle.wait().await, RunEnd::Completed);
}

/// A form that waits beside a command that holds the run.
fn beside_work() -> Value {
    flow5(
        json!({ "details": form(), "work": command(HOLD) }),
        json!([]),
    )
}

#[test]
fn the_second_of_two_answers_is_refused() {
    block_on(async {
        let w = world(vec![]);
        let handle = w.start(&beside_work()).await;
        let run = handle.run_id.clone();
        w.reaches(&run, "details", WorkflowStepStatus::Waiting)
            .await;
        let first = reply(&w, &run, Some("details"), version()).await;
        assert!(matches!(first, Ok(Decided::Stored)), "{first:?}");
        let second = answers(&[("version", "2.0")]);
        let why = refused(reply(&w, &run, Some("details"), second).await);
        assert!(why.contains("details"), "{why}");
        let (_, output) = left(&w, &run, "details");
        assert!(output.unwrap().contains("1.0"));
        w.create("go");
        assert_eq!(handle.wait().await, RunEnd::Completed);
    });
}

#[tokio::test]
async fn an_answer_to_an_earlier_attempt_is_refused() {
    let w = world(vec![
        ScriptedReply::TextOnly(CONTRADICTED),
        ScriptedReply::TextOnly(CONFIRMED),
    ]);
    let check = json!({
        "type": "check", "role": "builder", "prompt": "ok?",
        "repeat": { "from": "details", "max_attempts": 2 },
    });
    let workflow = flow5(
        json!({ "details": form(), "check": check }),
        json!([link("details", "answered", "check")]),
    );
    let run = waits(&w, &workflow).await;
    let handle = continued(reply(&w, &run, None, version()).await);
    assert_eq!(handle.wait().await, RunEnd::Waiting);
    assert_eq!(w.attempts(&run, "details").len(), 2);

    let to = |attempt| {
        let service = &w.service;
        service.answer(
            &run,
            Some("details"),
            Some(attempt),
            version(),
            PromptMode::Never,
        )
    };
    let why = refused(to(1).await);
    assert!(why.contains("attempt 1"), "{why}");
    assert!(still_waits(&w, &run, "details"));
    assert_eq!(continued(to(2).await).wait().await, RunEnd::Completed);
}

#[tokio::test]
async fn approve_and_reject_refuse_a_form_and_name_answer() {
    let w = world(vec![]);
    let run = waits(&w, &only_form()).await;
    for approve in [true, false] {
        let decided = w
            .service
            .decide(&run, None, None, approve, "x", PromptMode::Never)
            .await;
        let why = refused(decided);
        assert!(
            why.contains("`answer`") && why.contains("`decline`"),
            "{why}"
        );
    }
    assert!(still_waits(&w, &run, "details"));
}

#[tokio::test]
async fn answer_and_decline_refuse_an_approval_and_name_approve() {
    let w = world(vec![]);
    let run = waits(&w, &flow5(json!({ "ask": approval() }), json!([]))).await;
    for given in [version(), Reply::Decline] {
        let why = refused(reply(&w, &run, None, given).await);
        assert!(
            why.contains("`approve`") && why.contains("`reject`"),
            "{why}"
        );
    }
    assert!(still_waits(&w, &run, "ask"));
}

#[tokio::test]
async fn without_a_step_the_only_waiting_one_is_meant() {
    let w = world(vec![]);
    let steps = json!({ "details": form(), "more": form() });
    let run = waits(&w, &flow5(steps, json!([]))).await;
    let why = refused(reply(&w, &run, None, version()).await);
    assert!(why.contains("details") && why.contains("more"), "{why}");
    let handle = continued(reply(&w, &run, Some("more"), version()).await);
    assert_eq!(handle.wait().await, RunEnd::Waiting);
    let handle = continued(reply(&w, &run, None, version()).await);
    assert_eq!(handle.wait().await, RunEnd::Completed);
}

/// Every world here runs with `--yes`.
#[tokio::test]
async fn yes_mode_does_not_answer() {
    let w = world(vec![]);
    assert!(w.processor.auto_approve);
    let run = waits(&w, &only_form()).await;
    assert!(still_waits(&w, &run, "details"));
}

#[tokio::test]
async fn a_form_waits_after_a_restart_and_is_answered() {
    let dir = folder();
    let first = world_on_file(&dir, vec![]);
    let run = waits(&first, &only_form()).await;
    drop(first);

    let second = world_on_file(&dir, vec![]);
    let report = second.service.status(Some(&run)).await.unwrap();
    assert_eq!(report.waiting[0].message, "Release a parser?");
    let fields = form_of(&report.run, "details").expect("a form");
    let names: Vec<_> = fields.iter().map(|field| field.name.as_str()).collect();
    assert_eq!(names, ["version", "testers"]);
    assert!(form_of(&report.run, "nope").is_none());
    let handle = continued(reply(&second, &run, None, version()).await);
    assert_eq!(handle.wait().await, RunEnd::Completed);
}

#[test]
fn an_interrupted_run_keeps_the_answer_for_resume() {
    block_on(async {
        let w = world(vec![]);
        let handle = w.start(&beside_work()).await;
        let run = handle.run_id.clone();
        w.reaches(&run, "details", WorkflowStepStatus::Waiting)
            .await;
        w.reaches(&run, "work", WorkflowStepStatus::Running).await;
        w.take_over(&run, "dead", 0);
        assert_eq!(handle.wait().await, RunEnd::LostOwnership);

        let decided = reply(&w, &run, None, version()).await.unwrap();
        assert!(matches!(decided, Decided::NeedsResume), "{decided:?}");
        w.create("go");
        let handle = w.resume(&run).await.unwrap();
        assert_eq!(handle.wait().await, RunEnd::Completed);
        assert_eq!(w.attempts(&run, "details").len(), 1, "asked once");
    });
}

#[tokio::test]
async fn another_folder_cannot_answer() {
    let w = world(vec![]);
    let run = waits(&w, &only_form()).await;
    let elsewhere = folder();
    let other = service(&w.processor, elsewhere.path());
    for given in [version(), Reply::Decline] {
        let answered = other.answer(&run, None, None, given, PromptMode::Never);
        let why = refused(answered.await);
        assert!(why.contains("belongs to"), "{why}");
    }
    assert!(still_waits(&w, &run, "details"));
}

#[tokio::test]
async fn waiting_uses_no_place_and_no_agent_start() {
    let w = world(vec![ScriptedReply::TextOnly("fine")]);
    let mut workflow = flow5(
        json!({ "details": form(), "build": agent(), "after": command("echo x") }),
        json!([link("build", "done", "after")]),
    );
    workflow["limits"] = json!({ "parallel": 1, "agent_starts": 1 });
    let run = waits(&w, &workflow).await;
    assert_eq!(left(&w, &run, "after").0.as_deref(), Some("done"));
    assert_eq!(w.attempts(&run, "details")[0].session_id, None);
    assert_eq!(w.request_count(), 1);
}

/// Everything that is logged while it is installed.
#[derive(Clone, Default)]
struct Logged(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Logged {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn no_log_holds_an_answer() {
    let logged = Logged::default();
    let writer = logged.clone();
    let layer = tracing_subscriber::fmt::layer().with_writer(move || writer.clone());
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(layer));
    let w = world(vec![]);
    let mut events = w.events();
    let run = waits(&w, &only_form()).await;
    let bad = answers(&[("version", "zebra-1"), ("testers", "zebra-2")]);
    refused(reply(&w, &run, None, bad).await);
    let handle = continued(reply(&w, &run, None, answers(&[("version", "zebra-3")])).await);
    assert_eq!(handle.wait().await, RunEnd::Completed);
    tracing::info!("the capture works");
    let text = String::from_utf8(logged.0.lock().unwrap().clone()).unwrap();
    assert!(text.contains("the capture works"));
    assert!(!text.contains("zebra"), "{text}");
    let seen = updates(&mut events);
    assert!(!format!("{seen:?}").contains("zebra"), "{seen:?}");
}

#[tokio::test]
async fn the_status_names_the_commands_of_the_step() {
    let w = world(vec![]);
    let steps = json!({ "details": form(), "ask": approval() });
    let run = waits(&w, &flow5(steps, json!([]))).await;
    let report = w.service.status(Some(&run)).await.unwrap();
    let text = render::status(&report, "/workflow");
    let short = render::short_run_id(&run);
    for command in [
        format!("`/workflow answer {short} details"),
        format!("`/workflow decline {short} details"),
        format!("`/workflow approve {short} ask"),
        format!("`/workflow reject {short} ask"),
    ] {
        assert!(text.contains(&command), "{command}: {text}");
    }
    assert!(
        !text.contains(&format!("approve {short} details")),
        "{text}"
    );
    for field in ["version", "testers"] {
        assert!(text.contains(field), "{text}");
    }
}

/// A target of each kind, and one that no kind is known for.
const KINDS: [&str; 6] = ["slack", "github", "linear", "notion", "webhook", "other"];

/// What a target of `kind` is told about the step `details`, which waits for `waits`.
fn told(kind: &str, waits: WaitKind, name_step: bool) -> Value {
    let mut run = ScheduledRun::start(
        "run-1".into(),
        JobSource::Config,
        "nightly".into(),
        "/work".into(),
        RunTrigger::Schedule,
        "local".into(),
    );
    run.workflow = Some("release".into());
    run.workflow_run_id = Some("0123456789abcdef".into());
    let target = serde_json::from_value(json!({ "kind": kind, "target": "T-1" }));
    let waiting = WaitingStep {
        step: "details".into(),
        attempt: 1,
        kind: waits,
    };
    waiting_payload_for(&target.expect("a target"), &run, &waiting, name_step)
}

#[test]
fn the_message_of_a_form_says_waiting_for_an_answer() {
    for kind in KINDS {
        let text = told(kind, WaitKind::Answer, false).to_string();
        for part in ["details", "cdmn workflow answer 01234567"] {
            assert!(text.contains(part), "{kind}: {part}: {text}");
        }
        assert!(!text.contains("approv"), "{kind}: {text}");
        let named = told(kind, WaitKind::Answer, true).to_string();
        let command = "cdmn workflow answer 01234567 details";
        assert!(named.contains(command), "{kind}: {named}");
    }
    let webhook = told("webhook", WaitKind::Answer, false);
    assert_eq!(webhook["outcome"], "waiting for an answer");
    let notion = told("notion", WaitKind::Answer, false);
    let outcome = &notion["properties"]["Outcome"]["rich_text"][0]["text"]["content"];
    assert_eq!(outcome, "waiting for an answer");
}

#[test]
fn the_message_of_an_approval_is_unchanged() {
    assert_eq!(
        told("slack", WaitKind::Approval, false)["text"],
        "Scheduled job `nightly` waits for approval: workflow `release`, step `details`, run \
         01234567. To approve: `cdmn workflow approve 01234567`"
    );
    let webhook = told("webhook", WaitKind::Approval, false);
    assert_eq!(webhook["outcome"], "waiting for approval");
}

#[test]
fn a_list_of_runs_shows_the_state_of_a_form() {
    let mut run = ScheduledRun::start(
        "run-1".into(),
        JobSource::Config,
        "nightly".into(),
        "/work".into(),
        RunTrigger::Schedule,
        "local".into(),
    );
    run.standing = Some(RunStanding::WaitingForAnswer);
    assert_eq!(run_state(&run), "waiting for an answer");
    run.standing = Some(RunStanding::Waiting);
    assert_eq!(run_state(&run), "waiting for approval");
}
