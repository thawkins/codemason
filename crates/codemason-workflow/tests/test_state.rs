//! Tests for the rules that decide what runs next.

use std::sync::Arc;

use codemason_workflow::{
    Exit, Outcome, OutputView, RunState, Severity, StateError, Workflow, validate,
};

use Exit::{Approved, Confirmed, Contradicted, Done, Failed, Rejected, Uncertain};

const FIXTURE: &str = include_str!("fixtures/implement-and-review.json");

const NONE: [&str; 0] = [];

fn example() -> RunState {
    RunState::new(Arc::new(Workflow::parse(FIXTURE).unwrap()))
}

/// A run of command steps `cmds` and checks `(id, repeat from)` with 2
/// attempts each, joined by `links` of `(from, on, to)`.
fn state(cmds: &[&str], checks: &[(&str, &str)], links: &[(&str, &str, &str)]) -> RunState {
    let mut steps: Vec<String> = cmds
        .iter()
        .map(|id| format!(r#""{id}":{{"type":"command","run":"x"}}"#))
        .collect();
    steps.extend(checks.iter().map(|(id, from)| {
        format!(
            r#""{id}":{{"type":"check","run":"x","repeat":{{"from":"{from}","max_attempts":2}}}}"#
        )
    }));
    let links: Vec<String> = links
        .iter()
        .map(|(from, on, to)| format!(r#"{{"from":"{from}","on":"{on}","to":"{to}"}}"#))
        .collect();
    let text = format!(
        r#"{{"version":1,"name":"w","steps":{{{}}},"links":[{}]}}"#,
        steps.join(","),
        links.join(",")
    );
    let wf = Workflow::parse(&text).unwrap();
    let issues = validate(&wf);
    assert!(
        issues.iter().all(|i| i.severity == Severity::Warning),
        "{issues:?}"
    );
    RunState::new(Arc::new(wf))
}

/// `a`, then `b` and `c` in parallel, joined by `d`.
fn diamond() -> RunState {
    state(
        &["a", "b", "c", "d"],
        &[],
        &[
            ("a", "done", "b"),
            ("a", "done", "c"),
            ("b", "done", "d"),
            ("c", "done", "d"),
        ],
    )
}

/// Outer loop `a..d` around inner loop `b..c`.
fn nested() -> RunState {
    state(
        &["a", "b"],
        &[("c", "b"), ("d", "a")],
        &[
            ("a", "done", "b"),
            ("b", "done", "c"),
            ("c", "confirmed", "d"),
        ],
    )
}

fn apply_all(state: &mut RunState, results: &[(&str, Exit)]) {
    for (step, exit) in results {
        state.apply(step, *exit).unwrap();
    }
}

fn failed(step: &str, exit: Exit) -> Option<Outcome> {
    Some(Outcome::Failed {
        step: step.into(),
        exit,
    })
}

#[test]
fn join_waits_for_both_branches() {
    let mut s = diamond();
    assert_eq!(s.active(), ["a"]);
    apply_all(&mut s, &[("a", Done)]);
    assert_eq!(s.active(), ["b", "c"]);
    apply_all(&mut s, &[("b", Done)]);
    assert_eq!(s.active(), ["c"]);
    apply_all(&mut s, &[("c", Done)]);
    assert_eq!(s.active(), ["d"]);
    assert_eq!(s.outcome(), None);
    apply_all(&mut s, &[("d", Done)]);
    assert_eq!(s.active(), NONE);
    assert_eq!(s.outcome(), Some(Outcome::Completed));
}

#[test]
fn join_runs_when_one_branch_was_skipped() {
    // `a` chooses `b` (done) or `c` (failed); both lead to `d`.
    let mut s = state(
        &["a", "b", "c", "d"],
        &[],
        &[
            ("a", "done", "b"),
            ("a", "failed", "c"),
            ("b", "done", "d"),
            ("c", "done", "d"),
        ],
    );
    apply_all(&mut s, &[("a", Done), ("b", Done)]);
    assert_eq!(s.active(), ["d"]);
    assert_eq!(s.output_view("c"), OutputView::Skipped);
    assert_eq!(s.output_view("b"), OutputView::Latest);
    assert_eq!(s.output_view("d"), OutputView::Empty);
}

#[test]
fn all_dead_links_skip_the_step_and_its_successors() {
    let mut s = state(
        &["a", "b", "c"],
        &[],
        &[("a", "failed", "b"), ("b", "done", "c")],
    );
    apply_all(&mut s, &[("a", Done)]);
    assert_eq!(s.output_view("b"), OutputView::Skipped);
    assert_eq!(s.output_view("c"), OutputView::Skipped);
    assert_eq!(s.outcome(), Some(Outcome::Completed));
}

#[test]
fn unlinked_failure_fails_the_run() {
    let mut s = diamond();
    apply_all(&mut s, &[("a", Done), ("b", Failed)]);
    assert_eq!(s.active(), NONE);
    assert_eq!(s.outcome(), failed("b", Failed));
    // `c` was running when `b` failed: its result is accepted and changes nothing.
    assert_eq!(
        s.apply("c", Confirmed),
        Err(StateError::WrongExit {
            step: "c".into(),
            exit: Confirmed
        })
    );
    assert_eq!(s.apply("c", Failed), Ok(()));
    assert_eq!(s.active(), NONE);
    assert_eq!(s.outcome(), failed("b", Failed));
    // Steps that were not running then are still refused.
    assert_eq!(s.apply("d", Done), Err(StateError::NotActive("d".into())));
    assert_eq!(s.apply("b", Done), Err(StateError::NotActive("b".into())));
    assert_eq!(
        s.apply("ghost", Done),
        Err(StateError::UnknownStep("ghost".into()))
    );
}

#[test]
fn unlinked_check_and_approval_exits_end_the_run() {
    let check = r#"{"type":"check","run":"x"}"#;
    let approval = r#"{"type":"approval","message":"ok?"}"#;
    for (step, exit, expected) in [
        (check, Confirmed, Some(Outcome::Completed)),
        (approval, Approved, Some(Outcome::Completed)),
        (check, Uncertain, failed("s", Uncertain)),
        (approval, Rejected, failed("s", Rejected)),
    ] {
        let text = format!(r#"{{"version":1,"name":"w","steps":{{"s":{step}}},"links":[]}}"#);
        let mut s = RunState::new(Arc::new(Workflow::parse(&text).unwrap()));
        apply_all(&mut s, &[("s", exit)]);
        assert_eq!(s.outcome(), expected, "{exit:?}");
    }
}

#[test]
fn failure_does_not_activate_a_join() {
    // `c` already fired its link, so `b` failing decides the last link of `d`.
    let mut s = diamond();
    apply_all(&mut s, &[("a", Done), ("c", Done), ("b", Failed)]);
    assert_eq!(s.active(), NONE);
    assert_eq!(s.apply("d", Done), Err(StateError::NotActive("d".into())));
}

#[test]
fn linked_failure_continues() {
    let mut s = state(&["a", "b"], &[], &[("a", "failed", "b")]);
    apply_all(&mut s, &[("a", Failed)]);
    assert_eq!(s.active(), ["b"]);
    assert_eq!(s.outcome(), None);
}

#[test]
fn contradicted_restarts_the_body() {
    let mut s = example();
    apply_all(
        &mut s,
        &[("build", Done), ("test", Done), ("review", Contradicted)],
    );
    assert_eq!(s.active(), ["build"]);
    assert_eq!(s.output_view("review"), OutputView::Latest);
    assert_eq!(s.output_view("test"), OutputView::Empty);
    assert_eq!(s.outcome(), None);
}

#[test]
fn feedback_is_empty_on_the_first_attempt() {
    assert_eq!(example().output_view("review"), OutputView::Empty);
}

#[test]
fn contradicted_check_skipped_on_a_later_attempt_reads_as_skipped() {
    // `k` runs only when `a` fails, so `a` passing on the second attempt skips it.
    let mut s = state(&["a"], &[("k", "a")], &[("a", "failed", "k")]);
    apply_all(&mut s, &[("a", Failed), ("k", Contradicted)]);
    assert_eq!(s.active(), ["a"]);
    // Still undecided: `a` can read why it runs again.
    assert_eq!(s.output_view("k"), OutputView::Latest);
    apply_all(&mut s, &[("a", Done)]);
    assert_eq!(s.output_view("k"), OutputView::Skipped);
    assert_eq!(s.outcome(), Some(Outcome::Completed));
}

#[test]
fn attempts_run_out() {
    let mut s = example();
    let attempt = [("build", Done), ("test", Done), ("review", Contradicted)];
    apply_all(&mut s, &attempt);
    apply_all(&mut s, &attempt);
    assert_eq!(s.active(), ["build"]);
    apply_all(&mut s, &attempt);
    assert_eq!(s.active(), NONE);
    assert_eq!(s.outcome(), failed("review", Contradicted));
}

#[test]
fn last_contradicted_follows_its_link() {
    let mut s = state(
        &["a", "fix"],
        &[("k", "a")],
        &[("a", "done", "k"), ("k", "contradicted", "fix")],
    );
    apply_all(&mut s, &[("a", Done), ("k", Contradicted)]);
    assert_eq!(s.active(), ["a"]);
    apply_all(&mut s, &[("a", Done), ("k", Contradicted)]);
    assert_eq!(s.active(), ["fix"]);
}

#[test]
fn uncertain_never_repeats() {
    let mut s = example();
    apply_all(
        &mut s,
        &[("build", Done), ("test", Done), ("review", Uncertain)],
    );
    assert_eq!(s.active(), ["accept"]);
}

#[test]
fn outer_loop_resets_inner_attempts_and_feedback() {
    let mut s = nested();
    // The inner loop uses one of its two attempts, then passes.
    apply_all(&mut s, &[("a", Done), ("b", Done), ("c", Contradicted)]);
    assert_eq!(s.active(), ["b"]);
    assert_eq!(s.output_view("c"), OutputView::Latest);
    apply_all(
        &mut s,
        &[("b", Done), ("c", Confirmed), ("d", Contradicted)],
    );
    assert_eq!(s.active(), ["a"]);
    assert_eq!(s.output_view("c"), OutputView::Empty);
    assert_eq!(s.output_view("d"), OutputView::Latest);
    // The inner loop has both attempts again, and its reset does not give the
    // outer loop an attempt back.
    apply_all(&mut s, &[("a", Done), ("b", Done), ("c", Contradicted)]);
    assert_eq!(s.active(), ["b"]);
    apply_all(
        &mut s,
        &[("b", Done), ("c", Confirmed), ("d", Contradicted)],
    );
    assert_eq!(s.outcome(), failed("d", Contradicted));
}

#[test]
fn link_from_outside_the_loop_survives_a_reset() {
    // `out` feeds the middle of the loop `a..k` and runs once.
    let mut s = state(
        &["a", "m", "out"],
        &[("k", "a")],
        &[("a", "done", "m"), ("out", "done", "m"), ("m", "done", "k")],
    );
    assert_eq!(s.active(), ["a", "out"]);
    apply_all(
        &mut s,
        &[("out", Done), ("a", Done), ("m", Done), ("k", Contradicted)],
    );
    assert_eq!(s.active(), ["a"]);
    assert_eq!(s.output_view("out"), OutputView::Latest);
    apply_all(&mut s, &[("a", Done)]);
    assert_eq!(s.active(), ["m"]);
}

#[test]
fn apply_rejects_inactive_step_and_wrong_exit() {
    let mut s = example();
    assert_eq!(
        s.apply("test", Done),
        Err(StateError::NotActive("test".into()))
    );
    assert_eq!(
        s.apply("build", Confirmed),
        Err(StateError::WrongExit {
            step: "build".into(),
            exit: Confirmed
        })
    );
    assert_eq!(
        s.apply("ghost", Done),
        Err(StateError::UnknownStep("ghost".into()))
    );
    assert_eq!(s.active(), ["build"]);
    // A finished step cannot finish twice.
    s.apply("build", Done).unwrap();
    assert_eq!(
        s.apply("build", Done),
        Err(StateError::NotActive("build".into()))
    );
}

/// Builds a fresh run.
type Fresh = fn() -> RunState;

#[test]
fn replay_matches_live_state() {
    let runs: [(Fresh, &[&str], &[(&str, Exit)]); 3] = [
        (
            example,
            &["build", "test", "review", "accept"],
            &[
                ("build", Done),
                ("test", Done),
                ("review", Contradicted),
                ("build", Done),
                ("test", Done),
                ("review", Uncertain),
                ("accept", Approved),
            ],
        ),
        (
            nested,
            &["a", "b", "c", "d"],
            &[
                ("a", Done),
                ("b", Done),
                ("c", Contradicted),
                ("b", Done),
                ("c", Confirmed),
                ("d", Contradicted),
                ("a", Done),
                ("b", Failed),
            ],
        ),
        (
            diamond,
            &["a", "b", "c", "d"],
            &[("a", Done), ("b", Failed), ("c", Done)],
        ),
    ];
    for (fresh, steps, results) in runs {
        let mut live = fresh();
        for n in 1..=results.len() {
            apply_all(&mut live, &results[n - 1..n]);
            let mut replayed = fresh();
            apply_all(&mut replayed, &results[..n]);
            assert_eq!(replayed.active(), live.active(), "after {n}");
            assert_eq!(replayed.outcome(), live.outcome(), "after {n}");
            for step in steps {
                assert_eq!(
                    replayed.output_view(step),
                    live.output_view(step),
                    "{step} after {n}"
                );
            }
        }
        assert!(live.outcome().is_some());
    }
}
