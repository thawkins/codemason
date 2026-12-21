//! Validation tests: each builds a small workflow with one fault.

use codemason_workflow::{Issue, Severity, Workflow, validate};

/// Parse a workflow with role `r` and the given steps/links, then validate it.
fn check(name: &str, limits: &str, steps: &str, links: &str) -> Vec<Issue> {
    let text = format!(
        r#"{{"version":1,"name":"{name}","roles":{{"r":{{"agent":"general"}}}},
        "limits":{limits},"steps":{{{steps}}},"links":[{links}]}}"#
    );
    validate(&Workflow::parse(&text).expect("test workflow parses"))
}

fn run(steps: &str, links: &str) -> Vec<Issue> {
    check("w", "{}", steps, links)
}

fn agent(id: &str) -> String {
    format!(r#""{id}":{{"type":"agent","role":"r","prompt":"p"}}"#)
}

fn cmd(id: &str) -> String {
    format!(r#""{id}":{{"type":"command","run":"x"}}"#)
}

fn link(from: &str, on: &str, to: &str) -> String {
    format!(r#"{{"from":"{from}","on":"{on}","to":"{to}"}}"#)
}

/// A check step with a command, optionally repeating from `from`.
fn rcheck(id: &str, from: &str, attempts: u32) -> String {
    format!(
        r#""{id}":{{"type":"check","run":"x","repeat":{{"from":"{from}","max_attempts":{attempts}}}}}"#
    )
}

fn has(issues: &[Issue], step: Option<&str>, sev: Severity, frag: &str) -> bool {
    issues
        .iter()
        .any(|i| i.step.as_deref() == step && i.severity == sev && i.message.contains(frag))
}

fn errs(issues: &[Issue]) -> usize {
    issues
        .iter()
        .filter(|i| i.severity == Severity::Error)
        .count()
}

#[test]
fn unknown_role() {
    let steps = r#""build":{"type":"agent","role":"ghost","prompt":"p"}"#;
    assert!(has(
        &run(steps, ""),
        Some("build"),
        Severity::Error,
        "ghost"
    ));
}

#[test]
fn unknown_link_target() {
    let i = run(&cmd("build"), &link("build", "done", "ghost"));
    assert!(has(&i, Some("build"), Severity::Error, "ghost"));
}

#[test]
fn unknown_link_source() {
    let i = run(&cmd("build"), &link("ghost", "done", "build"));
    assert!(has(&i, None, Severity::Error, "ghost"));
}

#[test]
fn wrong_exit_for_step_type() {
    let steps = format!("{},{}", agent("build"), cmd("t"));
    let i = run(&steps, &link("build", "confirmed", "t"));
    assert!(has(&i, Some("build"), Severity::Error, "confirmed"));
}

#[test]
fn unknown_repeat_from() {
    let steps = format!("{},{}", cmd("build"), rcheck("rv", "ghost", 3));
    let i = run(&steps, &link("build", "done", "rv"));
    assert!(has(&i, Some("rv"), Severity::Error, "ghost"));
}

#[test]
fn bad_ids() {
    let i = check("../x", "{}", &cmd("Build!"), "");
    assert!(has(&i, Some("Build!"), Severity::Error, "id"));
    assert!(has(&i, None, Severity::Error, "../x"));
}

#[test]
fn cycle() {
    let steps = format!("{},{}", cmd("a"), cmd("b"));
    let links = format!("{},{}", link("a", "done", "b"), link("b", "done", "a"));
    let i = run(&steps, &links);
    assert!(
        i.iter()
            .any(|i| i.step.is_some() && i.message.contains("cycle")),
        "{i:?}"
    );
}

#[test]
fn duplicate_link() {
    let steps = format!("{},{}", cmd("build"), cmd("t"));
    let links = format!("{0},{0}", link("build", "done", "t"));
    assert!(has(
        &run(&steps, &links),
        Some("build"),
        Severity::Error,
        "duplicate"
    ));
}

#[test]
fn no_steps() {
    assert!(has(&run("", ""), None, Severity::Error, "no steps"));
}

#[test]
fn repeat_not_before() {
    let steps = format!("{},{}", cmd("build"), rcheck("rv", "rv", 3));
    let i = run(&steps, &link("build", "done", "rv"));
    assert!(has(&i, Some("rv"), Severity::Error, "before"));
    // `from` that is a later step.
    let steps = format!("{},{}", rcheck("rv", "later", 3), cmd("later"));
    let i = run(&steps, &link("rv", "confirmed", "later"));
    assert!(has(&i, Some("rv"), Severity::Error, "before"));
}

#[test]
fn attempts_out_of_range() {
    for n in [1, 11] {
        let steps = format!("{},{}", cmd("build"), rcheck("rv", "build", n));
        let i = run(&steps, &link("build", "done", "rv"));
        assert!(has(&i, Some("rv"), Severity::Error, "2-10"), "{n}: {i:?}");
    }
}

#[test]
fn link_leaves_loop() {
    let steps = format!(
        "{},{},{},{}",
        cmd("build"),
        cmd("mid"),
        rcheck("rv", "build", 3),
        cmd("out")
    );
    let links = [
        link("build", "done", "mid"),
        link("mid", "done", "rv"),
        link("mid", "failed", "out"),
        link("rv", "confirmed", "out"),
    ]
    .join(",");
    let i = run(&steps, &links);
    assert!(has(&i, Some("mid"), Severity::Error, "loop"), "{i:?}");
    // The check itself may leave the loop.
    assert!(
        !i.iter()
            .any(|x| x.step.as_deref() == Some("rv") && x.message.contains("loop"))
    );
}

#[test]
fn loops_overlap() {
    // a -> b -> c -> d; loop1 body {a,b,c}, loop2 body {b,c,d}: neither contains the other.
    let steps = format!(
        "{},{},{},{}",
        cmd("a"),
        cmd("b"),
        rcheck("c", "a", 3),
        rcheck("d", "b", 3)
    );
    let links = [
        link("a", "done", "b"),
        link("b", "done", "c"),
        link("c", "confirmed", "d"),
    ]
    .join(",");
    let i = run(&steps, &links);
    assert!(
        i.iter()
            .any(|x| x.step.is_some() && x.message.contains("overlap")),
        "{i:?}"
    );
}

#[test]
fn nested_loops_and_shared_target_are_clean() {
    // inner loop (b..c) inside outer loop (a..d).
    let steps = format!(
        "{},{},{},{}",
        cmd("a"),
        cmd("b"),
        rcheck("c", "b", 3),
        rcheck("d", "a", 3)
    );
    let links = [
        link("a", "done", "b"),
        link("b", "done", "c"),
        link("c", "confirmed", "d"),
    ]
    .join(",");
    assert_eq!(errs(&run(&steps, &links)), 0, "{:?}", run(&steps, &links));
    // Two links from one step to the same target on different exits.
    let steps = format!("{},{}", cmd("a"), cmd("b"));
    let links = format!("{},{}", link("a", "done", "b"), link("a", "failed", "b"));
    assert_eq!(errs(&run(&steps, &links)), 0);
}

#[test]
fn zero_limits() {
    for lim in [
        r#"{"parallel":0}"#,
        r#"{"minutes":0}"#,
        r#"{"agent_starts":0}"#,
    ] {
        let i = check("w", lim, &cmd("a"), "");
        assert!(has(&i, None, Severity::Error, "at least 1"), "{lim}: {i:?}");
    }
    let steps = r#""a":{"type":"command","run":"x","timeout_secs":0}"#;
    assert!(has(
        &run(steps, ""),
        Some("a"),
        Severity::Error,
        "at least 1"
    ));
}

#[test]
fn check_shape() {
    let both = r#""c":{"type":"check","role":"r","prompt":"p","run":"x"}"#;
    assert!(has(&run(both, ""), Some("c"), Severity::Error, "check"));
    let neither = r#""c":{"type":"check"}"#;
    assert!(has(&run(neither, ""), Some("c"), Severity::Error, "check"));
    let no_prompt = r#""c":{"type":"check","role":"r"}"#;
    assert!(has(
        &run(no_prompt, ""),
        Some("c"),
        Severity::Error,
        "prompt"
    ));
}

#[test]
fn parallel_writers_warn() {
    let steps = format!("{},{}", agent("a"), cmd("b"));
    let i = run(&steps, "");
    assert!(has(&i, Some("a"), Severity::Warning, "parallel"), "{i:?}");
    assert_eq!(errs(&i), 0);
    // Ordered steps do not warn.
    let i = run(&steps, &link("a", "done", "b"));
    assert!(i.iter().all(|x| x.severity != Severity::Warning), "{i:?}");
}

#[test]
fn reports_all_faults() {
    let steps = r#""build":{"type":"agent","role":"ghost","prompt":"p"}"#;
    let i = run(steps, &link("build", "done", "nowhere"));
    assert_eq!(errs(&i), 2, "{i:?}");
}
