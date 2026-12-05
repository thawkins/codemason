//! The progress events a run publishes survive the end of the run until the
//! frontend drains them. The runner used to clear the whole handle (snapshot
//! and event queue) before returning, so every event the frontend had not
//! polled yet was lost; a short run lost all of its progress lines.

use std::sync::atomic::AtomicBool;

use codemason_bench::{
    BenchProgressHandle, BenchRunEvent, BenchRunOptions, BenchTarget, MockBenchModelRunner,
    init_suite, resolve_selected_model, run_target_with_progress,
};

#[test]
fn test_bench_progress_events_survive_the_end_of_the_run() {
    let root = crate::test_temp_dir().expect("tempdir");
    init_suite(root.path(), "humaneval", false, false).expect("init humaneval");
    let selection =
        resolve_selected_model("anthropic/claude-sonnet-4-20250514").expect("resolve model");
    let runner = MockBenchModelRunner::new(
        selection,
        vec!["def add(a, b):\n    return a + b".to_string()],
    );
    let progress = BenchProgressHandle::default();

    run_target_with_progress(
        root.path(),
        &runner,
        "/bench run humaneval",
        &BenchTarget::Suite("humaneval".to_string()),
        &BenchRunOptions::default(),
        &AtomicBool::new(false),
        Some(&progress),
    )
    .expect("run humaneval");

    let events = progress.drain_events();
    assert!(
        events
            .iter()
            .any(|event| matches!(event, BenchRunEvent::SuiteStarted { .. })),
        "the suite-started event must still be drainable, got: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, BenchRunEvent::CaseFinished { .. })),
        "the case-finished event must still be drainable, got: {events:?}"
    );
    assert!(
        progress.snapshot().is_none(),
        "the snapshot ends with the run"
    );
}
