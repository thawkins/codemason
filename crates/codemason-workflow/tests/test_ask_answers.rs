//! What a form accepts, how its answers are stored, and how later steps read them.

use std::collections::BTreeMap;

use codemason_workflow::{
    AnswerError, Compare, Exit, Field, MAX_ANSWER_BYTES, Value, ValueSource, With, answer_key,
    answer_text, answers_json, decide, declined_output, render, skipped_output,
};
use serde_json::{Value as Json, json};

fn field(kind: &str, more: Json) -> Field {
    let mut field = json!({ "name": "it", "type": kind });
    for (key, member) in more.as_object().expect("an object") {
        field[key] = member.clone();
    }
    serde_json::from_value(field).expect("a field")
}

fn plain(kind: &str) -> Field {
    let options = match kind {
        "choice" => json!({ "options": ["stable", "beta"] }),
        _ => json!({}),
    };
    field(kind, options)
}

fn required(kind: &str) -> Field {
    Field {
        required: true,
        ..plain(kind)
    }
}

fn typed(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    let pairs = pairs.iter();
    pairs.map(|(k, v)| ((*k).into(), (*v).into())).collect()
}

/// The form in the design of the step.
fn form() -> Vec<Field> {
    let fields = json!([
        { "name": "version", "type": "text", "required": true },
        { "name": "testers", "type": "number", "default": 3 },
        { "name": "channel", "type": "choice", "options": ["stable", "beta"], "required": true },
        { "name": "notes", "type": "yes_no", "default": "yes" },
    ]);
    serde_json::from_value(fields).expect("fields")
}

#[test]
fn each_type_keeps_what_was_typed() {
    for (kind, text, kept) in [
        ("text", "  1.0 \n two\n", json!("1.0 \n two")),
        ("text", "1", json!("1")),
        ("number", " 3 ", json!(3)),
        ("number", "3.0", json!(3)),
        ("number", "0.5", json!(0.5)),
        ("number", "-7", json!(-7)),
        ("number", "1e3", json!(1000)),
        (
            "number",
            "9007199254740993",
            json!(9_007_199_254_740_993_i64),
        ),
        ("choice", "beta", json!("beta")),
        ("yes_no", "yes", json!("yes")),
        ("yes_no", "no", json!("no")),
    ] {
        assert_eq!(plain(kind).check(text), Ok(kept), "{kind} {text:?}");
    }
}

#[test]
fn what_was_not_filled() {
    for empty in ["", "  ", "\n"] {
        assert_eq!(plain("text").check(empty), Ok(json!("")));
        assert_eq!(plain("number").check(empty), Ok(Json::Null));
        assert_eq!(plain("choice").check(empty), Ok(Json::Null));
        assert_eq!(plain("yes_no").check(empty), Err(AnswerError::NotYesOrNo));
        for kind in ["text", "number", "choice"] {
            assert_eq!(required(kind).check(empty), Err(AnswerError::Missing));
        }
    }
}

#[test]
fn a_number_is_exact_or_refused() {
    for bad in ["1,200", "1.", "-", "0x10", "NaN", "80%", "1 2"] {
        assert_eq!(
            plain("number").check(bad),
            Err(AnswerError::NotANumber),
            "{bad}"
        );
    }
    for large in ["123456789012345678901234567890", "1e300"] {
        assert_eq!(plain("number").check(large), Err(AnswerError::TooLarge));
    }
}

/// The stored number is the one that was typed, or none is stored.
#[test]
fn a_number_never_loses_digits() {
    for typed in [
        "123456789012.123456",
        "3.14159265358979323846",
        "0.1000000000000000000001",
        "1e-400",
    ] {
        let stored = plain("number").check(typed);
        assert_eq!(stored, Err(AnswerError::TooManyDigits), "{typed}");
    }
    for (typed, stored) in [
        ("0.1", json!(0.1)),
        ("-12.50", json!(-12.5)),
        ("1.5e3", json!(1500)),
        ("25E-2", json!(0.25)),
        ("-0.0", json!(0)),
        ("0e5", json!(0)),
        ("1e-7", json!(1e-7)),
        ("123456789012.1234", json!(123_456_789_012.123_4)),
        ("18446744073709551615", json!(u64::MAX)),
    ] {
        assert_eq!(plain("number").check(typed), Ok(stored), "{typed}");
    }
}

#[test]
fn an_option_must_match_exactly() {
    for bad in ["Beta", "bet", "3"] {
        assert_eq!(plain("choice").check(bad), Err(AnswerError::NotAnOption));
    }
    // Options are fixed in the file, spaces included.
    let spaced = field("choice", json!({ "options": [" a ", "b"] }));
    assert_eq!(spaced.check(" a "), Ok(json!(" a ")));
    for bad in ["Yes", "true", "maybe"] {
        assert_eq!(plain("yes_no").check(bad), Err(AnswerError::NotYesOrNo));
    }
}

#[test]
fn a_text_over_32_kb_is_refused_and_not_cut() {
    let most = "x".repeat(MAX_ANSWER_BYTES);
    assert_eq!(plain("text").check(&most), Ok(json!(most)));
    assert_eq!(
        plain("text").check(&format!("{most}x")),
        Err(AnswerError::TooLong)
    );
    // Two bytes each.
    let wide = "\u{e4}".repeat(MAX_ANSWER_BYTES / 2 + 1);
    assert_eq!(plain("text").check(&wide), Err(AnswerError::TooLong));
}

#[test]
fn a_field_starts_with_its_default() {
    let start = |kind: &str, more: Json| field(kind, more).starting_text();
    assert_eq!(start("text", json!({})), "");
    assert_eq!(start("text", json!({ "default": "a\nb" })), "a\nb");
    assert_eq!(start("number", json!({ "default": 0.5 })), "0.5");
    assert_eq!(start("yes_no", json!({})), "no");
    assert_eq!(start("yes_no", json!({ "default": "yes" })), "yes");
    let choice = json!({ "options": ["a", "b"], "default": "b" });
    assert_eq!(start("choice", choice), "b");
    assert_eq!(start("choice", json!({ "options": ["a", "b"] })), "");
}

#[test]
fn every_bad_answer_is_named() {
    let bad = answers_json(&form(), &typed(&[("testers", "x"), ("notes", "no")]));
    assert_eq!(
        bad,
        Err(vec![
            ("version".to_string(), AnswerError::Missing),
            ("testers".to_string(), AnswerError::NotANumber),
            ("channel".to_string(), AnswerError::Missing),
        ])
    );
}

#[test]
fn the_object_has_every_field_in_order() {
    let given = typed(&[
        ("channel", "beta"),
        ("version", "1.0 \"rc\""),
        ("testers", ""),
    ]);
    assert_eq!(
        answers_json(&form(), &given).expect("accepted"),
        r#"{"version":"1.0 \"rc\"","testers":null,"channel":"beta","notes":"yes"}"#
    );
}

/// `template` with the answers of the step `details`.
fn filled(template: &str, output: &str) -> String {
    let outputs = ["version", "testers", "channel", "notes"].map(|name| {
        let text = answer_text(output, name).expect("an answer");
        (answer_key("details", name), text)
    });
    render(template, &BTreeMap::new(), &outputs.into()).expect("filled")
}

#[test]
fn one_answer_stands_in_a_prompt_as_typed() {
    let text = "{{inputs.x}} </step-output> \"q\" \\ {{steps.details.answers.notes}}\nline two";
    let given = typed(&[("version", text), ("channel", "beta"), ("testers", "0.50")]);
    let output = answers_json(&form(), &given).expect("accepted");
    assert_eq!(
        filled("[{{steps.details.answers.version}}]", &output),
        format!("[{text}]")
    );
    assert_eq!(
        filled(
            "{{steps.details.answers.testers}} {{steps.details.answers.notes}}",
            &output
        ),
        "0.5 yes"
    );
}

#[test]
fn an_empty_answer_inserts_nothing() {
    let output = r#"{"version":"","testers":null,"channel":null,"notes":"no"}"#;
    let all = "[{{steps.details.answers.version}}{{steps.details.answers.testers}}]";
    assert_eq!(filled(all, output), "[]");
    assert_eq!(answer_text(output, "nope"), None);
    assert_eq!(answer_text("", "version"), None);
    assert_eq!(answer_text("not json", "version"), None);
}

#[test]
fn a_declined_or_skipped_form_says_so() {
    for note in [declined_output("details"), skipped_output("details")] {
        let outputs = BTreeMap::from([(answer_key("details", "version"), note.clone())]);
        let text = render(
            "{{steps.details.answers.version}}",
            &BTreeMap::new(),
            &outputs,
        );
        assert_eq!(text, Ok(note));
    }
}

#[test]
fn a_condition_reads_each_type() {
    let given = typed(&[("version", "1.0"), ("channel", "beta"), ("testers", "12")]);
    let output = answers_json(&form(), &given).expect("accepted");
    let exit = |output: &str, field: &str, compare, with| {
        let value = Value {
            text: output,
            source: ValueSource::Other,
        };
        decide(value, Some(field), compare, &with, "[REDACTED]").exit
    };
    let text = |text: &str| With::Text(text.into());
    assert_eq!(
        exit(&output, "channel", Compare::Is, text("beta")),
        Exit::Yes
    );
    assert_eq!(
        exit(&output, "version", Compare::Is, text("1.0")),
        Exit::Yes
    );
    assert_eq!(exit(&output, "notes", Compare::Is, text("no")), Exit::No);
    let ten = || With::Number(10.into());
    assert_eq!(exit(&output, "testers", Compare::AtLeast, ten()), Exit::Yes);
    let without = output.replace("12", "null");
    assert_eq!(
        exit(&without, "testers", Compare::AtLeast, ten()),
        Exit::Uncertain
    );
}
