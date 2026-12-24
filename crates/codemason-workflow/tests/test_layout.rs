//! Tests for the automatic step layout.

use codemason_workflow::{COLUMN, ROW, Workflow, layout};

/// A workflow of command steps joined by `done` links.
fn workflow(ids: &[&str], links: &[(&str, &str)]) -> Workflow {
    let steps: Vec<String> = ids
        .iter()
        .map(|id| format!(r#""{id}": {{"type": "command", "run": "true"}}"#))
        .collect();
    let links: Vec<String> = links
        .iter()
        .map(|(from, to)| format!(r#"{{"from": "{from}", "on": "done", "to": "{to}"}}"#))
        .collect();
    let text = format!(
        r#"{{"version": 1, "name": "t", "steps": {{{}}}, "links": [{}]}}"#,
        steps.join(","),
        links.join(",")
    );
    Workflow::parse(&text).expect("test workflow parses")
}

fn positions(workflow: &Workflow) -> Vec<(String, [f64; 2])> {
    layout(workflow).into_iter().collect()
}

fn assert_apart(workflow: &Workflow) {
    let placed = positions(workflow);
    assert_eq!(placed.len(), workflow.steps.len());
    for (i, (a, p)) in placed.iter().enumerate() {
        for (b, q) in &placed[i + 1..] {
            assert!(
                (p[0] - q[0]).abs() >= COLUMN || (p[1] - q[1]).abs() >= ROW,
                "{a} {p:?} overlaps {b} {q:?}"
            );
        }
    }
}

#[test]
fn chain_uses_one_row() {
    let w = workflow(
        &["build", "test", "review", "accept"],
        &[("build", "test"), ("test", "review"), ("review", "accept")],
    );
    let at = layout(&w);
    assert_eq!(at["build"], [0.0, 0.0]);
    assert_eq!(at["test"], [240.0, 0.0]);
    assert_eq!(at["review"], [480.0, 0.0]);
    assert_eq!(at["accept"], [720.0, 0.0]);
}

#[test]
fn branch_and_join() {
    let w = workflow(
        &["a", "b", "c", "d"],
        &[("a", "b"), ("a", "c"), ("b", "d"), ("c", "d")],
    );
    let at = layout(&w);
    assert_eq!(at["a"], [0.0, 0.0]);
    assert_eq!(at["b"], [240.0, 0.0]);
    assert_eq!(at["c"], [240.0, 120.0]);
    assert_eq!(at["d"], [480.0, 0.0]);
}

#[test]
fn join_follows_the_longest_path() {
    let w = workflow(&["a", "b", "c"], &[("a", "b"), ("b", "c"), ("a", "c")]);
    assert_eq!(layout(&w)["c"], [480.0, 0.0]);
}

#[test]
fn repeat_does_not_move_steps() {
    let file = |repeat: &str| {
        Workflow::parse(&format!(
            r#"{{"version": 1, "name": "t", "steps": {{
                "build": {{"type": "command", "run": "true"}},
                "verify": {{"type": "check", "run": "true"{repeat}}}
            }}, "links": [{{"from": "build", "on": "done", "to": "verify"}}]}}"#
        ))
        .expect("test workflow parses")
    };
    let looped = file(r#", "repeat": {"from": "build", "max_attempts": 3}"#);
    assert_eq!(layout(&looped), layout(&file("")));
}

#[test]
fn disconnected_step_is_placed_apart() {
    let w = workflow(&["a", "b", "lone"], &[("a", "b")]);
    assert_apart(&w);
}

#[test]
fn links_to_unknown_steps_are_ignored() {
    let w = workflow(&["a"], &[("ghost", "a"), ("a", "nowhere")]);
    assert_eq!(positions(&w), [("a".to_string(), [0.0, 0.0])]);
}

#[test]
fn saved_positions_win() {
    let mut w = workflow(&["a", "b"], &[]);
    // `b` is saved where `a` would be arranged, and `a` comes first in order.
    w.layout.insert("b".into(), [37.5, -10.0]);
    w.layout.insert("gone".into(), [0.0, 0.0]);
    let at = layout(&w);
    assert_eq!(at["b"], [37.5, -10.0]);
    assert_eq!(at.len(), 2);
    assert_apart(&w);
}

#[test]
fn unusable_saved_positions_are_replaced() {
    let mut w = workflow(&["a", "b", "c", "d", "e"], &[("a", "b")]);
    w.layout.insert("a".into(), [1e300, 0.0]);
    w.layout.insert("b".into(), [0.0, f64::NAN]);
    w.layout.insert("c".into(), [-1_000_001.0, 0.0]);
    w.layout.insert("d".into(), [1_000_000.0, -1_000_000.0]);
    w.layout.insert("e".into(), [1_000_000.0, -1_000_000.0]);
    let at = layout(&w);
    assert_eq!(at["a"], [0.0, 0.0]);
    assert_eq!(at["b"], [240.0, 0.0]);
    assert_eq!(at["c"], [0.0, 120.0]);
    assert_eq!(at["d"], [1_000_000.0, -1_000_000.0]);
    assert_eq!(at["e"], at["d"]);
}

#[test]
fn cycle_terminates() {
    let w = workflow(
        &["a", "b", "c"],
        &[("a", "b"), ("b", "c"), ("c", "a"), ("c", "c")],
    );
    assert_apart(&w);
}
