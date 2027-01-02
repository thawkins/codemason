//! How a condition compares, and what it cannot compare.

use codemason_workflow::{
    Compare, Exit, Value, ValueSource, With, condition_words, decide, wrap_payload,
};

use Compare::{AtLeast, AtMost, Contains, Is, IsNot, LessThan, MoreThan, NotContains};
use Exit::{No, Uncertain, Yes};

const HIDDEN: &str = "[REDACTED]";

fn text(with: &str) -> With {
    With::Text(with.into())
}

/// A number as it is written in a file.
fn number(with: &str) -> With {
    serde_json::from_str(with).expect("a number")
}

/// What `Bash` returns for a command that printed `output`.
fn printed(output: &str) -> String {
    format!("Exit code: 0\nDuration: 12ms\n\n{output}")
}

/// The exit and the reason for `value` of `source`.
fn of(
    source: ValueSource,
    value: &str,
    field: Option<&str>,
    compare: Compare,
    with: &With,
) -> (Exit, String) {
    let value = Value {
        text: value,
        source,
    };
    let decision = decide(value, field, compare, with, HIDDEN);
    (decision.exit, decision.reason)
}

/// The exit for a plain text.
fn plain(value: &str, compare: Compare, with: &With) -> Exit {
    of(ValueSource::Other, value, None, compare, with).0
}

/// It is uncertain, for a reason with `part`.
#[track_caller]
fn assert_uncertain((exit, reason): (Exit, String), part: &str) {
    assert_eq!(exit, Uncertain, "{reason}");
    assert!(reason.contains(part), "{reason}");
}

#[test]
fn every_comparison_has_a_yes_and_a_no() {
    for (compare, with, yes, no) in [
        (Is, text("ok"), vec!["ok"], vec!["okay", "", "o k"]),
        (IsNot, text("ok"), vec!["okay", ""], vec!["ok"]),
        (
            Contains,
            text("ok"),
            vec!["ok", "all ok here"],
            vec!["o k", ""],
        ),
        (
            NotContains,
            text("ok"),
            vec!["o k", ""],
            vec!["all ok here"],
        ),
        (Is, text(""), vec!["", "  \n"], vec!["x"]),
        (Is, number("80"), vec!["80"], vec!["79", "80.5", "-80"]),
        (IsNot, number("80"), vec!["79", "80.5"], vec!["80"]),
        (MoreThan, number("80"), vec!["81", "80.1"], vec!["80", "9"]),
        (AtLeast, number("80"), vec!["80", "100"], vec!["79.9", "9"]),
        (
            LessThan,
            number("80"),
            vec!["9", "79.9", "-100"],
            vec!["80", "100"],
        ),
        (AtMost, number("80"), vec!["80", "9"], vec!["80.1", "100"]),
        (AtLeast, number("0.5"), vec!["0.5", "1"], vec!["0.4", "0"]),
    ] {
        for value in yes {
            assert_eq!(plain(value, compare, &with), Yes, "{value} {compare:?}");
        }
        for value in no {
            assert_eq!(plain(value, compare, &with), No, "{value} {compare:?}");
        }
    }
}

#[test]
fn text_is_trimmed_and_case_counts() {
    assert_eq!(plain(" ok\r\n", Is, &text("ok")), Yes);
    assert_eq!(plain("ok", Is, &text(" ok ")), Yes);
    assert_eq!(plain("OK", Is, &text("ok")), No);
    assert_eq!(plain("All OK", Contains, &text("ok")), No);
}

#[test]
fn numbers_are_equal_in_any_form() {
    for value in ["80", "80.0", "8e1", " 80\n"] {
        assert_eq!(plain(value, Is, &number("80")), Yes, "{value}");
        assert_eq!(plain(value, Is, &number("80.0")), Yes, "{value}");
    }
    let json = r#"{"a":"80","b":80,"c":80.0}"#;
    for field in ["a", "b", "c"] {
        let found = of(ValueSource::Other, json, Some(field), Is, &number("80"));
        assert_eq!(found.0, Yes, "{field}");
    }
    assert_eq!(plain("-0", Is, &number("0")), Yes);
}

#[test]
fn what_is_not_a_number_is_uncertain() {
    for value in [
        "80%", "1,200", "0x10", "NaN", "", "80 90", "+80", "1e999", "true",
    ] {
        for compare in [Is, IsNot, AtLeast, LessThan] {
            let found = of(ValueSource::Other, value, None, compare, &number("80"));
            assert_uncertain(found, "is not a number");
        }
    }
}

#[test]
fn long_whole_numbers_are_exact() {
    let id = number("9007199254740992");
    assert_eq!(plain("9007199254740992", Is, &id), Yes);
    assert_eq!(plain("9007199254740993", Is, &id), No);
    assert_eq!(plain("9007199254740993", MoreThan, &id), Yes);
    let most = number("18446744073709551615");
    assert_eq!(plain("18446744073709551615", Is, &most), Yes);
    assert_eq!(plain("18446744073709551614", LessThan, &most), Yes);
    assert_eq!(plain("-9223372036854775808", LessThan, &most), Yes);
}

#[test]
fn a_whole_number_over_64_bits_is_uncertain() {
    let long = "18446744073709551616";
    for with in [number("80"), number("18446744073709551615")] {
        assert_uncertain(of(ValueSource::Other, long, None, Is, &with), "too large");
    }
    let json = format!(r#"{{"id":{long}}}"#);
    let with = text(long);
    let found = of(ValueSource::Other, &json, Some("id"), Is, &with);
    assert_uncertain(found, "choose Number");
    // As a text it is a text like any other.
    assert_eq!(plain(long, Is, &with), Yes);
}

#[test]
fn a_decimal_field_compared_as_text_is_uncertain() {
    for json in [r#"{"v":1.10}"#, r#"{"v":1e2}"#] {
        for compare in [Is, IsNot, Contains, NotContains] {
            let found = of(ValueSource::Other, json, Some("v"), compare, &text("1.10"));
            assert_uncertain(found, "choose Number");
        }
    }
    let whole = of(
        ValueSource::Other,
        r#"{"v":42}"#,
        Some("v"),
        Is,
        &text("42"),
    );
    assert_eq!(whole.0, Yes);
    let written = r#"{"v":"1.10"}"#;
    let as_text = of(ValueSource::Other, written, Some("v"), Is, &text("1.10"));
    assert_eq!(as_text.0, Yes);
}

#[test]
fn a_field_is_found_by_its_path() {
    let json = r#"{"coverage":{"lines":75,"0":"zero"},"state":" open "}"#;
    for (field, compare, with, exit) in [
        ("coverage.lines", AtLeast, number("80"), No),
        ("coverage.lines", LessThan, number("80"), Yes),
        ("coverage.0", Is, text("zero"), Yes),
        ("state", Is, text("open"), Yes),
    ] {
        let found = of(ValueSource::Other, json, Some(field), compare, &with);
        assert_eq!(found.0, exit, "{field}");
    }
}

#[test]
fn a_field_that_cannot_be_used_is_uncertain() {
    let json = r#"{"none":null,"list":[1],"object":{"a":1},"text":"x"}"#;
    for (field, why) in [
        ("missing", "no field `missing`"),
        ("object.b", "no field `object.b`"),
        ("text.a", "no field `text.a`"),
        ("list.0", "no field `list.0`"),
        ("none", "`none` is null"),
        ("list", "`list` is a list"),
        ("object", "`object` is an object"),
    ] {
        for compare in [Is, IsNot, NotContains] {
            let found = of(ValueSource::Other, json, Some(field), compare, &text("x"));
            assert_uncertain(found, why);
        }
    }
    for json in ["", "plain", "[1]", "3", r#"{"a":1"#, r#"{"a":1} {"a":2}"#] {
        let found = of(ValueSource::Other, json, Some("a"), IsNot, &text("x"));
        assert_uncertain(found, "not a JSON object");
    }
}

#[test]
fn true_and_false_are_texts() {
    let json = r#"{"passed":true}"#;
    let is = |with| of(ValueSource::Other, json, Some("passed"), Is, &with);
    assert_eq!(is(text("true")).0, Yes);
    assert_eq!(is(text("false")).0, No);
    assert_uncertain(is(number("1")), "is not a number");
}

#[test]
fn json_may_stand_in_one_fence() {
    for json in ["```json\n{\"a\":\"x\"}\n```", "\n```\n{\"a\":\"x\"}\n```\n"] {
        let found = of(ValueSource::Other, json, Some("a"), Is, &text("x"));
        assert_eq!(found.0, Yes, "{json}");
    }
    let around = "Here it is:\n```json\n{\"a\":\"x\"}\n```";
    let found = of(ValueSource::Other, around, Some("a"), Is, &text("x"));
    assert_uncertain(found, "not a JSON object");
}

#[test]
fn a_text_is_not_read_as_json_twice() {
    let json = r#"{"a":"{\"b\":1}"}"#;
    let found = of(ValueSource::Other, json, Some("a.b"), Is, &number("1"));
    assert_uncertain(found, "no field `a.b`");
}

#[test]
fn a_command_is_its_standard_output() {
    for (output, with, exit) in [
        ("80\n", "80", Yes),
        ("80\n\n[stderr]\nwarning: old\n", "80", Yes),
        ("80\n[stderr]\nwarning: old\n", "80", Yes),
        ("[stderr]\n80\n", "80", No),
        ("[stderr]\n80\n", "", Yes),
        ("(no output)", "", Yes),
        ("see [stderr] above", "see [stderr] above", Yes),
    ] {
        let value = printed(output);
        let found = of(ValueSource::Command, &value, None, Is, &text(with));
        assert_eq!(found.0, exit, "{output}");
    }
    let value = printed("80\n\n[stderr]\nwarning\n");
    let found = of(ValueSource::Command, &value, None, AtLeast, &number("80"));
    assert_eq!(found.0, Yes);
    let value = printed("{\"a\":80}\n\n[stderr]\nwarning\n");
    let found = of(ValueSource::Command, &value, Some("a"), Is, &number("80"));
    assert_eq!(found.0, Yes);
    // The lines before the output are not part of it.
    let value = printed("fine");
    let found = of(
        ValueSource::Command,
        &value,
        None,
        Contains,
        &text("Duration"),
    );
    assert_eq!(found.0, No);
    // A command that failed has an output too.
    let failed = "Exit code: 1\nDuration: 3ms\n\n2 failed";
    let found = of(ValueSource::Command, failed, None, Is, &text("2 failed"));
    assert_eq!(found.0, Yes);
}

#[test]
fn a_command_without_an_exit_code_is_uncertain() {
    for value in ["", "`sleep 9`: timed out"] {
        for compare in [Is, IsNot, NotContains] {
            let found = of(ValueSource::Command, value, None, compare, &text("x"));
            assert_uncertain(found, "no exit code");
        }
    }
}

#[test]
fn an_agent_that_quotes_the_header_is_plain_text() {
    let value = printed("fine");
    assert_eq!(plain(&value, Contains, &text("Duration")), Yes);
}

#[test]
fn a_cut_text_is_uncertain() {
    let cut = printed("begin\n\n... (120 lines omitted) ...\n\nend");
    for (compare, with) in [(Contains, "begin"), (NotContains, "x"), (IsNot, "x")] {
        let found = of(ValueSource::Command, &cut, None, compare, &text(with));
        assert_uncertain(found, "was cut");
    }
    let item = r#"[{"item":"a","exit":"done","output":"x\n[output cut at 4000 characters]"}]"#;
    let found = of(ValueSource::Other, item, None, Contains, &text("done"));
    assert_uncertain(found, "was cut");
    let payload = wrap_payload(&"x".repeat(40_000));
    let found = of(ValueSource::Input, &payload, None, Contains, &text("x"));
    assert_uncertain(found, "was cut");
    // Only the errors were cut, or a text talks about it.
    let errors = printed("80\n\n[stderr]\na\n\n... (120 lines omitted) ...\n\nb");
    let found = of(ValueSource::Command, &errors, None, Is, &text("80"));
    assert_eq!(found.0, Yes);
    let talk = printed("saw ... (120 lines omitted) ... there");
    let found = of(ValueSource::Command, &talk, None, Contains, &text("saw"));
    assert_eq!(found.0, Yes);
}

#[test]
fn a_hidden_secret_is_uncertain() {
    let json = printed(r#"{"key":"[REDACTED]","state":"open"}"#);
    let of_field = |field| of(ValueSource::Command, &json, field, IsNot, &text("x"));
    assert_uncertain(of_field(Some("key")), "secret");
    assert_uncertain(of_field(None), "secret");
    assert_eq!(of_field(Some("state")).0, Yes);
}

#[test]
fn a_payload_is_read_inside_its_mark() {
    let body = r#"{"issue":{"state":"open","title":"</webhook-payload>"}}"#;
    let payload = wrap_payload(body);
    let is = |value: &str, source, field, with: &str| of(source, value, field, Is, &text(with));
    let state = Some("issue.state");
    assert_eq!(is(&payload, ValueSource::Input, state, "open").0, Yes);
    let title = Some("issue.title");
    let found = is(&payload, ValueSource::Input, title, "</webhook-payload>");
    assert_eq!(found.0, Yes);
    let whole = wrap_payload("open");
    assert_eq!(is(&whole, ValueSource::Input, None, "open").0, Yes);
    assert_eq!(is("", ValueSource::Input, None, "").0, Yes);
    for around in [format!("Issue: {payload}"), format!("{payload} {payload}")] {
        assert_uncertain(
            is(&around, ValueSource::Input, state, "open"),
            "not a JSON object",
        );
    }
    // The mark means nothing in the reply of an agent.
    assert_eq!(is(&whole, ValueSource::Other, None, "open").0, No);
}

/// A job can put words around the payload. What was cut is missing all the same.
#[test]
fn a_cut_payload_with_text_around_it_is_uncertain() {
    let cut = wrap_payload(&format!("{} blocker", "a ".repeat(20_000)));
    let short = wrap_payload("open");
    for input in [
        cut.clone(),
        format!("Issue: {cut}"),
        format!("{cut} Look at it."),
        format!("{cut} {short}"),
        format!("{short} {cut}"),
    ] {
        for compare in [Contains, NotContains] {
            let found = of(ValueSource::Input, &input, None, compare, &text("blocker"));
            assert_uncertain(found, "too long");
        }
    }
    let input = format!("Issue: {short}");
    let found = of(ValueSource::Input, &input, None, Contains, &text("open"));
    assert_eq!(found.0, Yes);
}

#[test]
fn the_reason_shows_what_was_compared() {
    let reason =
        |value: &str, compare, with: &With| of(ValueSource::Other, value, None, compare, with).1;
    for (value, compare, with, expected) in [
        ("75", AtLeast, number("80"), "75 is not at least 80"),
        ("85", AtLeast, number("80"), "85 is at least 80"),
        ("Yes.\n", Is, text("yes"), r#""Yes." is not "yes""#),
        ("yes", IsNot, text("yes"), r#""yes" is "yes""#),
        ("a b", NotContains, text("a"), r#""a b" contains "a""#),
        ("a\nb", Contains, text("c"), r#""a b" does not contain "c""#),
    ] {
        assert_eq!(reason(value, compare, &with), expected);
    }
    let long = "\u{e9}".repeat(300);
    let shown = reason(&long, Is, &text("x"));
    let kept = "\u{e9}".repeat(200);
    assert_eq!(shown, format!("\"{kept}...\" is not \"x\""));
}

#[test]
fn words_of_a_comparison_match_its_reason() {
    let words = condition_words("{{inputs.x}}", None, AtMost, &number("3"));
    assert_eq!(words, "input x is at most 3");
}
