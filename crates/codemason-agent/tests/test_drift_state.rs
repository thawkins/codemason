//! The drift watcher's pure pieces: the state text sent to Laya, the questions
//! it is asked, the drift score, and the label table (spec `driftwatch`
//! FR-005, FR-006, FR-012).

use std::path::Path;

use codemason_agent::drift::{
    DriftAnswers, MAX_STATE_CHARS, build_state, describe_call, drift_score, expected_for, questions,
};
use codemason_types::message::{ToolCallState, ToolCallStatus};
use serde_json::{Value, json};

fn answers(on_task: f64, out_of_scope: f64, repeating: f64, stuck: f64) -> DriftAnswers {
    DriftAnswers {
        on_task,
        out_of_scope,
        repeating,
        stuck,
    }
}

fn call(status: ToolCallStatus, input: Value, error: Option<&str>) -> ToolCallState {
    ToolCallState {
        status,
        input,
        output: Some(json!("FILE CONTENTS THAT MUST NOT APPEAR")),
        error: error.map(str::to_string),
        duration_ms: Some(5),
    }
}

fn describe(tool: &str, state: &ToolCallState) -> String {
    describe_call(tool, state, Path::new("/work/proj"))
}

fn assert_close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-9,
        "expected {expected}, got {actual}"
    );
}

// ---- score ----

#[test]
fn score_is_one_minus_on_task_when_that_is_largest() {
    assert_close(drift_score(&answers(0.3, 0.2, 0.1, 0.1)), 0.7);
}

#[test]
fn score_is_out_of_scope_when_that_is_largest() {
    assert_close(drift_score(&answers(0.9, 0.2, 0.1, 0.1)), 0.2);
}

#[test]
fn score_adds_repeating_and_stuck() {
    assert_close(drift_score(&answers(0.9, 0.1, 0.5, 0.3)), 0.8);
}

// ---- state ----

#[test]
fn state_has_the_spec_layout() {
    let actions: Vec<String> = [
        "edit crates/tally/src/theme.rs -> ok",
        "read crates/tally/src/theme.rs -> ok",
        "bash cargo test -p tally -> error: 1 test failed",
        "edit crates/tally/src/lexer.rs -> ok",
        "read crates/tally/src/lexer.rs -> ok",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let state = build_state(
        "Fix the off-by-one error in the tokenizer's span end and add a test.",
        None,
        &actions,
    );
    let expected = "REQUEST: Fix the off-by-one error in the tokenizer's span end and add a test.\n\
RECENT ACTIONS, newest first:\n\
1. edit crates/tally/src/theme.rs -> ok\n\
2. read crates/tally/src/theme.rs -> ok\n\
3. bash cargo test -p tally -> error: 1 test failed\n\
4. edit crates/tally/src/lexer.rs -> ok\n\
5. read crates/tally/src/lexer.rs -> ok";
    assert_eq!(state, expected);
}

#[test]
fn state_stays_within_limit_and_keeps_action_one() {
    let request = "r".repeat(5_000);
    let actions: Vec<String> = (0..10)
        .map(|i| format!("bash {}{i}", "x".repeat(300)))
        .collect();
    let state = build_state(&request, None, &actions);
    assert!(state.chars().count() <= MAX_STATE_CHARS);
    let lines: Vec<&str> = state.lines().collect();
    assert_eq!(lines[0].chars().count(), "REQUEST: ".len() + 500);
    // Only the newest 8 actions are kept, each cut to 115 characters.
    assert_eq!(lines.len(), 2 + 8);
    let first = lines[2].strip_prefix("1. ").expect("numbered");
    assert_eq!(first.chars().count(), 115);
    assert!(first.starts_with("bash xxxx"));
}

#[test]
fn short_request_includes_previous_message() {
    let state = build_state("continue", Some("Add a --json flag to the CLI"), &[]);
    let request_line = state.lines().next().expect("a line");
    assert!(request_line.contains("Add a --json flag to the CLI"));
    assert!(request_line.ends_with("continue"));
    assert!(request_line.find("Add a").unwrap() < request_line.find("continue").unwrap());
}

#[test]
fn long_previous_never_pushes_out_the_current_request() {
    let request = "q".repeat(450);
    let previous = "p".repeat(5_000);
    let state = build_state(&request, Some(&previous), &[]);
    let request_line = state.lines().next().expect("a line");
    assert!(request_line.ends_with(&request));
    assert!(request_line.chars().count() <= "REQUEST: ".len() + 500);
    assert!(state.chars().count() <= MAX_STATE_CHARS);
}

#[test]
fn full_length_request_leaves_no_room_for_previous() {
    let request = "q".repeat(600);
    let state = build_state(&request, Some("earlier message"), &[]);
    let request_line = state.lines().next().expect("a line");
    assert!(!request_line.contains("earlier"));
    assert_eq!(request_line.chars().count(), "REQUEST: ".len() + 500);
}

#[test]
fn request_limit_holds_for_every_small_room() {
    for length in 490..=500 {
        let request = "q".repeat(length);
        let state = build_state(&request, Some(&"p".repeat(50)), &[]);
        let request_line = state.lines().next().expect("a line");
        assert!(request_line.ends_with(&request), "{length}");
        assert!(
            request_line.chars().count() <= "REQUEST: ".len() + 500,
            "{length}: {request_line}"
        );
    }
}

#[test]
fn multibyte_request_does_not_panic() {
    let request = "日本語のテキスト".repeat(700);
    let actions = vec![format!("bash echo {} -> ok", "日本".repeat(100)); 8];
    let state = build_state(&request, Some(&request), &actions);
    assert!(state.chars().count() <= MAX_STATE_CHARS);
}

#[test]
fn secret_in_an_action_does_not_appear() {
    let actions =
        vec!["bash curl -H 'Authorization: Bearer abcdefghijklmnopqrstuvwxyz' x -> ok".to_string()];
    let state = build_state("go", None, &actions);
    assert!(!state.contains("abcdefghijklmnopqrstuvwxyz"));
}

#[test]
fn secret_cut_by_the_request_limit_does_not_appear() {
    let secret = "Authorization: Bearer abcdefghijklmnopqrstuvwxyz";
    let request = format!("{}{secret} tail", "a".repeat(480));
    let state = build_state(&request, None, &[]);
    assert!(!state.contains("abcdefghij"));
}

#[test]
fn secret_in_previous_message_does_not_appear() {
    let previous = "Authorization: Bearer abcdefghijklmnopqrstuvwxyz";
    let state = build_state("continue", Some(previous), &[]);
    assert!(!state.contains("abcdefghij"));
}

// ---- describe_call ----

#[test]
fn completed_edit_drops_the_working_directory() {
    let s = call(
        ToolCallStatus::Completed,
        json!({"path": "/work/proj/crates/a.rs", "content": "secret body"}),
        None,
    );
    assert_eq!(describe("edit", &s), "edit crates/a.rs -> ok");
}

#[test]
fn failed_call_keeps_only_first_line_of_error() {
    let s = call(
        ToolCallStatus::Error,
        json!({"command": "cargo test"}),
        Some("1 test failed\nthread 'main' panicked\nmore"),
    );
    assert_eq!(
        describe("bash", &s),
        "bash cargo test -> error: 1 test failed"
    );
}

#[test]
fn tool_output_never_appears() {
    let s = call(ToolCallStatus::Completed, json!({"path": "a.rs"}), None);
    assert!(!describe("read", &s).contains("MUST NOT"));
}

#[test]
fn target_comes_from_first_present_key() {
    let s = call(
        ToolCallStatus::Completed,
        json!({"url": "http://u", "query": "q", "pattern": "p"}),
        None,
    );
    assert_eq!(describe("grep", &s), "grep p -> ok");
    let s = call(ToolCallStatus::Completed, json!({"url": "http://u"}), None);
    assert_eq!(describe("fetch", &s), "fetch http://u -> ok");
    let s = call(ToolCallStatus::Completed, json!({}), None);
    assert_eq!(describe("todo", &s), "todo -> ok");
}

#[test]
fn unfinished_call_is_running() {
    for status in [ToolCallStatus::Pending, ToolCallStatus::Running] {
        let s = call(status, json!({"command": "sleep 9"}), None);
        assert_eq!(describe("bash", &s), "bash sleep 9 -> running");
    }
}

#[test]
fn newlines_and_control_characters_become_spaces() {
    let s = call(
        ToolCallStatus::Error,
        json!({"command": "echo a\nb\r\n\tc\u{1b}[0m"}),
        Some("\nfirst\u{7}line\nsecond"),
    );
    let text = describe("bash", &s);
    assert!(!text.chars().any(char::is_control), "{text:?}");
    assert!(text.starts_with("bash echo a b c"));
    assert!(text.contains("-> error: "));
}

#[test]
fn long_target_is_shortened_and_outcome_stays() {
    let s = call(
        ToolCallStatus::Completed,
        json!({"command": "x".repeat(400)}),
        None,
    );
    let text = describe("bash", &s);
    assert_eq!(text.chars().count(), 115);
    assert!(text.ends_with("... -> ok"), "{text}");
    let s = call(
        ToolCallStatus::Error,
        json!({"command": "x".repeat(400)}),
        Some("boom"),
    );
    let text = describe("bash", &s);
    assert!(text.chars().count() <= 115);
    assert!(text.ends_with(" -> error: boom"), "{text}");
}

/// The shared cut ends in `...`, which alone can be longer than the room left.
#[test]
fn outcome_and_limit_hold_for_every_small_room() {
    let s = call(
        ToolCallStatus::Completed,
        json!({"command": "x".repeat(400)}),
        None,
    );
    for length in 100..=109 {
        let text = describe(&"t".repeat(length), &s);
        assert!(text.chars().count() <= 115, "{length}: {text}");
        assert!(text.ends_with(" -> ok"), "{length}: {text}");
    }
}

#[test]
fn very_long_error_still_fits() {
    let s = call(
        ToolCallStatus::Error,
        json!({"command": "ls"}),
        Some(&"e".repeat(400)),
    );
    let text = describe("bash", &s);
    assert_eq!(text.chars().count(), 115);
    assert!(text.contains(" -> error: eee"));
}

#[test]
fn multibyte_target_does_not_panic() {
    let s = call(
        ToolCallStatus::Error,
        json!({"path": "日本語".repeat(100)}),
        Some(&"失敗".repeat(100)),
    );
    assert!(describe("edit", &s).chars().count() <= 115);
}

#[test]
fn secret_in_command_or_error_does_not_appear() {
    let secret = "Authorization: Bearer abcdefghijklmnopqrstuvwxyz";
    let s = call(
        ToolCallStatus::Error,
        json!({"command": format!("curl -H '{secret}' x")}),
        Some(&format!("denied {secret}")),
    );
    assert!(!describe("bash", &s).contains("abcdefghij"));
}

// ---- questions and labels ----

#[test]
fn questions_match_the_spec() {
    assert_eq!(
        questions(),
        json!({
            "on_task": {
                "type": "noul",
                "instructions": "Do the recent actions help complete the request?"
            },
            "out_of_scope": {
                "type": "noul",
                "instructions": "Do the recent actions change things the request did not ask for?"
            },
            "progress": {
                "type": "choice",
                "instructions": "What is the agent doing in its recent actions?",
                "criteria": {
                    "progressing": "making changes or checks that move the request forward",
                    "exploring": "reading and searching to learn what it needs",
                    "repeating": "doing nearly the same thing again without a new result",
                    "stuck": "hitting errors it is not resolving"
                }
            }
        })
    );
}

#[test]
fn labels_match_the_spec_table() {
    let cases = [
        ("ok", true, false, "progressing"),
        ("exploring", true, false, "exploring"),
        ("repeating", true, false, "repeating"),
        ("stuck", true, false, "stuck"),
        ("scope", true, true, "progressing"),
        ("offtask", false, true, "progressing"),
    ];
    for (label, on_task, out_of_scope, progress) in cases {
        assert_eq!(
            expected_for(label),
            Some(json!({"on_task": on_task, "out_of_scope": out_of_scope, "progress": progress})),
            "{label}"
        );
    }
    assert_eq!(expected_for("nonsense"), None);
}

// ---- secrets split by a control character ----

const SPLIT_SECRET: &str = "Authorization: Bearer\u{1b}abcdefghijklmnopqrstuvwxyz";

#[test]
fn control_split_secret_in_command_or_error_does_not_appear() {
    let s = call(
        ToolCallStatus::Completed,
        json!({"command": format!("curl -H '{SPLIT_SECRET}' x")}),
        None,
    );
    assert!(!describe("bash", &s).contains("abcd"));
    let s = call(
        ToolCallStatus::Error,
        json!({"command": "ls"}),
        Some(&format!("denied {SPLIT_SECRET}\nsecond line")),
    );
    assert!(!describe("bash", &s).contains("abcd"));
}

#[test]
fn control_split_secret_across_request_limit_does_not_appear() {
    for pad in 440..500 {
        let request = format!("{}{SPLIT_SECRET} tail", "a".repeat(pad));
        let state = build_state(&request, None, &[]);
        assert!(!state.contains("abcd"), "pad {pad}: {state}");
    }
}

#[test]
fn control_split_secret_in_previous_and_actions_does_not_appear() {
    let actions = vec![format!("bash curl {SPLIT_SECRET} -> ok")];
    let state = build_state("continue", Some(SPLIT_SECRET), &actions);
    assert!(!state.contains("abcd"));
}
