//! Filling in the form of a workflow step in the terminal.

// A module of the binary: only some of it is called from here.
#[path = "../src/workflow_form.rs"]
mod workflow_form;

use std::collections::BTreeMap;

use codemason_workflow::Field;
use serde_json::json;
use workflow_form::{STORED_NOTE, ask, check_names, split_answers};

fn words(words: &[&str]) -> Vec<String> {
    words.iter().map(ToString::to_string).collect()
}

fn pairs(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    let owned = |(name, value): &(&str, &str)| ((*name).to_string(), (*value).to_string());
    pairs.iter().map(owned).collect()
}

fn form() -> Vec<Field> {
    let fields = json!([
        { "name": "version", "label": "Version", "type": "text", "required": true },
        { "name": "limit", "type": "number", "default": 5, "help": "Most files" },
        { "name": "target", "type": "choice", "options": ["staging", "live"] },
        { "name": "dry", "label": "Only try", "type": "yes_no" },
    ]);
    serde_json::from_value(fields).expect("fields")
}

/// What is sent after `typed`, and what the terminal showed.
fn fill(given: &[(&str, &str)], typed: &str) -> (Option<BTreeMap<String, String>>, String) {
    let mut shown = Vec::new();
    let sent = ask(&form(), pairs(given), &mut typed.as_bytes(), &mut shown);
    let shown = String::from_utf8(shown).expect("text");
    (sent.expect("the terminal works"), shown)
}

#[test]
fn words_are_split_into_step_and_answers() {
    let typed = words(&["details", "notes=a=b", "version=1 2"]);
    let (step, given) = split_answers(&typed).expect("split");
    assert_eq!(step, Some("details"));
    assert_eq!(given, pairs(&[("notes", "a=b"), ("version", "1 2")]));

    let typed = words(&["notes="]);
    let (step, given) = split_answers(&typed).expect("split");
    assert_eq!((step, given), (None, pairs(&[("notes", "")])));
    assert_eq!(split_answers(&[]), Ok((None, BTreeMap::new())));

    let twice = split_answers(&words(&["a=1", "a=2"])).expect_err("twice");
    assert!(twice.contains("`a`"), "{twice}");
    let loose = split_answers(&words(&["details", "loose"])).expect_err("no answer");
    assert!(loose.contains("`loose`"), "{loose}");
}

#[test]
fn an_unknown_name_lists_the_names_of_the_form() {
    assert_eq!(check_names(&form(), &pairs(&[("version", "1")])), Ok(()));
    let why = check_names(&form(), &pairs(&[("verison", "1")])).expect_err("unknown");
    for name in ["`verison`", "`version`", "`limit`", "`target`", "`dry`"] {
        assert!(why.contains(name), "{name}: {why}");
    }
}

#[test]
fn every_field_is_asked_in_order() {
    let (sent, shown) = fill(&[], "1.0\n\n2\ny\nyes\n");
    let expected = [
        ("version", "1.0"),
        ("limit", "5"),
        ("target", "live"),
        ("dry", "yes"),
    ];
    assert_eq!(sent, Some(pairs(&expected)));
    let at = |text: &str| {
        shown
            .find(text)
            .unwrap_or_else(|| panic!("{text}: {shown}"))
    };
    assert!(at("`Version` (required)") < at("Most files"));
    assert!(at("Most files") < at("[5]: "));
    assert!(at("[5]: ") < at("  2. live"));
    assert!(at("  2. live") < at("`Only try` (yes or no) [no]"));
    // All of it is shown again before anything is sent.
    let end = &shown[at("Your answers:")..];
    for line in [
        "`Version`: 1.0",
        "`limit`: 5",
        "`target`: live",
        "`Only try`: yes",
    ] {
        assert!(end.contains(line), "{line}: {end}");
    }
    assert!(end.contains(STORED_NOTE), "{end}");
}

#[test]
fn a_bad_answer_is_asked_again() {
    let (sent, shown) = fill(&[], "\n1.0\nmany\n7\n3\nstaging\nperhaps\nno\ny\n");
    let sent = sent.expect("sent");
    assert_eq!(sent["version"], "1.0");
    assert_eq!(sent["limit"], "7");
    assert_eq!(sent["target"], "staging");
    for why in [
        "needs an answer",
        "is not a number",
        "is not one of the options",
    ] {
        assert!(shown.contains(why), "{why}: {shown}");
    }
    assert!(shown.contains("must be yes or no"), "{shown}");
}

#[test]
fn a_given_answer_is_not_asked() {
    let given = [("version", "1.0"), ("limit", "8"), ("dry", "yes")];
    let (sent, shown) = fill(&given, "live\ny\n");
    let sent = sent.expect("sent");
    assert_eq!((&*sent["limit"], &*sent["target"]), ("8", "live"));
    assert!(!shown.contains("`Version` (required)"), "{shown}");

    // One that the field does not accept is.
    let given = [
        ("version", "1.0"),
        ("limit", "x"),
        ("target", "live"),
        ("dry", "no"),
    ];
    let (sent, shown) = fill(&given, "9\ny\n");
    assert_eq!(sent.expect("sent")["limit"], "9");
    assert!(shown.contains("is not a number"), "{shown}");
}

#[test]
fn the_end_of_input_stores_nothing() {
    for typed in ["", "1.0\n", "1.0\n\n\n\n"] {
        assert_eq!(fill(&[], typed).0, None, "{typed:?}");
    }
}

#[test]
fn only_yes_sends() {
    for (typed, is_sent) in [
        ("y", true),
        ("YES", true),
        ("", false),
        ("n", false),
        ("ok", false),
    ] {
        let (sent, _) = fill(&[], &format!("1.0\n\n\n\n{typed}\n"));
        assert_eq!(sent.is_some(), is_sent, "{typed:?}");
    }
}

#[test]
fn control_characters_of_a_form_are_not_printed() {
    let fields = json!([{
        "name": "a", "label": "L\u{1b}[2J", "help": "H\u{1b}[2J", "type": "choice",
        "options": ["O\u{1b}[2J"],
    }]);
    let fields: Vec<Field> = serde_json::from_value(fields).expect("fields");
    let mut shown = Vec::new();
    let sent = ask(
        &fields,
        BTreeMap::new(),
        &mut "1\ny\n".as_bytes(),
        &mut shown,
    );
    assert!(sent.expect("the terminal works").is_some());
    assert!(
        !shown.contains(&0x1b),
        "{}",
        String::from_utf8_lossy(&shown)
    );
}
