//! What `cdmn scheduled run` prints for a finished run.

use super::answer;
use codemason_agent::scheduled::FinishedRun;
use codemason_types::{JobSource, RunOutcome, RunTrigger, ScheduledRun};

fn finished(outcome: Option<RunOutcome>, detail: Option<&str>, reply: Option<&str>) -> FinishedRun {
    let mut run = ScheduledRun::start(
        "r1".to_string(),
        JobSource::App,
        "tides".to_string(),
        "/project".to_string(),
        RunTrigger::Manual,
        "local".to_string(),
    );
    run.outcome = outcome;
    run.detail = detail.map(str::to_string);
    FinishedRun {
        run,
        reply: reply.map(str::to_string),
    }
}

/// A research update is no agent turn: it succeeds without a reply.
#[test]
fn run_of_a_research_update_is_a_success() {
    let success = Some(RunOutcome::Success);
    for (detail, reply, printed) in [
        (Some("no findings changed"), None, "no findings changed"),
        (None, None, "Done."),
        (Some("a note"), Some("the reply"), "the reply"),
    ] {
        let answered = answer(finished(success, detail, reply), "tides");
        assert_eq!(answered, Ok(printed.to_string()));
    }
}

/// The outcome decides, also when there is a reply.
#[test]
fn a_run_that_did_not_succeed_is_a_failure() {
    for (outcome, word) in [
        (Some(RunOutcome::Error), "error"),
        (Some(RunOutcome::Cancelled), "cancelled"),
        (Some(RunOutcome::Skipped), "skipped"),
        (None, "unfinished"),
    ] {
        let answered = answer(
            finished(outcome, Some("why"), Some("half a reply")),
            "tides",
        );
        assert_eq!(
            answered,
            Err(format!("run r1 of `tides` ended as {word}: why"))
        );
    }
}
