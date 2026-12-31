//! The list of a For each step, and the result that the step leaves.

use codemason_workflow::Exit;
use codemason_workflow::items::{
    ItemResult, ListSource, check_env, item_text, parse_items, results_json,
};
use serde_json::{Value, json};

fn list(text: &str) -> Result<Vec<Value>, String> {
    parse_items(text, ListSource::Text, 40).map_err(|e| e.to_string())
}

fn command(output: &str) -> Result<Vec<Value>, String> {
    let text = format!("Exit code: 0\nDuration: 5ms\n\n{output}");
    parse_items(&text, ListSource::Command, 40).map_err(|e| e.to_string())
}

#[test]
fn texts_numbers_booleans_and_objects_are_items() {
    let items = list(r#" ["a b", 2.5, true, {"x": [1, null]}] "#).expect("a list");
    assert_eq!(
        items,
        [
            json!("a b"),
            json!(2.5),
            json!(true),
            json!({"x": [1, null]})
        ]
    );
    let texts: Vec<String> = items.iter().map(item_text).collect();
    assert_eq!(texts, ["a b", "2.5", "true", r#"{"x":[1,null]}"#]);
}

#[test]
fn an_empty_list_is_no_error() {
    assert_eq!(list("[]"), Ok(vec![]));
    assert_eq!(command("[]\n"), Ok(vec![]));
}

#[test]
fn null_and_arrays_are_refused_with_their_place() {
    assert_eq!(
        list(r#"["a", null]"#),
        Err(
            "item 2 of the list is null; an item is a text, a number, true, false or an object"
                .into()
        )
    );
    assert!(
        list(r#"[["a"]]"#)
            .unwrap_err()
            .starts_with("item 1 of the list is an array")
    );
}

#[test]
fn one_code_fence_is_accepted() {
    for text in [
        "```json\n[1]\n```",
        "```\n[1]\n```\n",
        "\n```JSON\n[1]\n```",
    ] {
        assert_eq!(list(text), Ok(vec![json!(1)]), "{text}");
    }
}

#[test]
fn anything_around_the_list_is_refused() {
    for text in [
        "Here is the list: [1]",
        "[1] and more",
        "```json\n[1]\n```\nDone.",
        "```json\n[1]\n```\n```json\n[2]\n```",
        "[1][2]",
        "",
        r#"{"items": [1]}"#,
        r#""[1]""#,
    ] {
        let error = list(text).unwrap_err();
        assert!(
            error.starts_with("the list is not a JSON array"),
            "{text}: {error}"
        );
    }
}

#[test]
fn a_list_that_is_cut_off_is_refused() {
    for text in [r#"["a", "b"#, r#"["a","#, "```json\n[1,"] {
        assert!(list(text).is_err(), "{text}");
        assert!(command(text).is_err(), "{text}");
    }
}

#[test]
fn the_header_and_stderr_of_a_command_do_not_count() {
    assert_eq!(
        command("[\"a\"]\n[stderr]\nwarning: [1]\n"),
        Ok(vec![json!("a")])
    );
    assert_eq!(command("[\n  \"a\"\n]\n"), Ok(vec![json!("a")]));
    // Without a last line break the marker follows at once.
    assert_eq!(command("[\"a\"][stderr]\nwarning"), Ok(vec![json!("a")]));
    assert!(command("[stderr]\nonly a warning").is_err());
}

#[test]
fn an_item_that_looks_like_the_marker_stays() {
    assert_eq!(
        command("[\"x\\n[stderr]\\ny\"]\n"),
        Ok(vec![json!("x\n[stderr]\ny")])
    );
}

#[test]
fn other_text_after_the_list_of_a_command_is_refused() {
    assert!(command("[1]\nfound 1 file\n").is_err());
    assert!(command("found:\n[1]\n").is_err());
}

/// A hook can replace the output, and then nothing says where it starts.
#[test]
fn the_output_of_a_command_without_a_header_is_read_whole() {
    let read = parse_items("[1]", ListSource::Command, 40);
    assert_eq!(read.map_err(|e| e.to_string()), Ok(vec![json!(1)]));
}

#[test]
fn more_than_max_items_is_refused() {
    let numbers = |count: usize| Value::from((0..count).collect::<Vec<_>>()).to_string();
    assert_eq!(list(&numbers(40)).map(|items| items.len()), Ok(40));
    assert_eq!(
        list(&numbers(41)),
        Err("the list has 41 items, max_items is 40".into())
    );
}

#[test]
fn a_zero_byte_or_a_long_item_cannot_be_an_environment_value() {
    assert_eq!(check_env("it's $(fine)\n"), Ok(()));
    assert_eq!(check_env(&"x".repeat(32_000)), Ok(()));
    let error = |item: &str| check_env(item).unwrap_err().to_string();
    assert_eq!(
        error(&"x".repeat(32_001)),
        "the item is too long for a command: 32001 bytes, at most 32000"
    );
    assert_eq!(
        error("a\0b"),
        "the item holds a zero byte, which a command cannot get"
    );
}

#[test]
fn results_keep_their_order_and_are_cut_at_4000_characters() {
    let result = |item: Value, exit, output: String| ItemResult { item, exit, output };
    let long = "\u{e9}".repeat(4_001);
    let text = results_json(vec![
        result(json!("b.md"), Exit::Done, "fine \"quoted\"\n".into()),
        result(json!({"x": 1}), Exit::Failed, long),
        result(json!(3), Exit::Done, "\u{e9}".repeat(4_000)),
    ])
    .expect("written");
    let read: Value = serde_json::from_str(&text).expect("a JSON array");
    assert_eq!(
        read[0],
        json!({"item": "b.md", "exit": "done", "output": "fine \"quoted\"\n"})
    );
    assert_eq!(read[1]["item"], json!({"x": 1}));
    assert_eq!(read[1]["exit"], "failed");
    let cut = format!(
        "{}\n[output cut at 4000 characters]",
        "\u{e9}".repeat(4_000)
    );
    assert_eq!(read[1]["output"], Value::from(cut));
    assert_eq!(read[2]["output"], Value::from("\u{e9}".repeat(4_000)));
    assert!(
        text.starts_with(r#"[{"item":"b.md","exit":"done","output":"#),
        "{text}"
    );
    assert_eq!(results_json(Vec::new()).expect("written"), "[]");
}
