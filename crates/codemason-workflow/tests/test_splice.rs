//! Tests for `splice`: only the changed part of a JSON text may change.

use codemason_workflow::{Rename, SpliceError, splice};
use serde_json::{Map, Value, json};

/// The value of `text`, ignoring a byte-order mark.
fn value(text: &str) -> Value {
    serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap()
}

/// Splice `new` into a text that spells out its whole value.
fn change(text: &str, new: Value) -> String {
    splice(text, &value(text), &new, &[]).unwrap()
}

fn rename(path: &[&str], from: &str, to: &str) -> Rename {
    Rename {
        path: path.iter().map(ToString::to_string).collect(),
        from: from.into(),
        to: to.into(),
    }
}

#[test]
fn no_change_is_identical() {
    for text in [
        "{\n  \"b\": 1,\n  \"a\": [1, 2]\n}\n",
        "{\n\t\"b\": 1,\n\n\t\"a\": {\n\t\t\"x\" : null\n\t}\n}",
        "{\r\n  \"b\": 1.0,\r\n  \"a\": 1e2\r\n}\r\n",
        "{\"b\":\"\\u0061\\/\",\"a\":[ ]}",
        "\u{feff}{ \"b\": 1 }  \n\n",
    ] {
        assert_eq!(change(text, value(text)), text);
    }
}

#[test]
fn replaces_only_the_value() {
    let text = "\u{feff}{\r\n\t\"b\" :  1.50,\r\n\t\"a\": {\"y\":\"\\u00e9\", \"x\":2}\r\n}\r\n";
    assert_eq!(
        change(
            text,
            json!({"b": 1.5, "a": {"y": "\u{e9}", "x": "\u{e9}\n"}})
        ),
        "\u{feff}{\r\n\t\"b\" :  1.50,\r\n\t\"a\": {\"y\":\"\\u00e9\", \"x\":\"\u{e9}\\n\"}\r\n}\r\n"
    );
    // A value that changes its kind is written in the style around it.
    assert_eq!(
        change(
            "{\n  \"a\": 1,\n  \"b\": 2\n}",
            json!({"a": {"x": 1}, "b": 2})
        ),
        "{\n  \"a\": {\n    \"x\": 1\n  },\n  \"b\": 2\n}"
    );
}

#[test]
fn inserts_after_the_last_member() {
    let new = json!({"b": 1, "a": {"x": [], "y": {"z": true}}});
    for (text, expected) in [
        (
            "{\n    \"b\": 1\n}\n",
            "{\n    \"b\": 1,\n    \"a\": {\n        \"x\": [],\n        \"y\": {\n            \"z\": true\n        }\n    }\n}\n",
        ),
        (
            "{\r\n\t\"b\": 1\r\n}",
            "{\r\n\t\"b\": 1,\r\n\t\"a\": {\r\n\t\t\"x\": [],\r\n\t\t\"y\": {\r\n\t\t\t\"z\": true\r\n\t\t}\r\n\t}\r\n}",
        ),
        (
            "{\"b\": 1}",
            "{\"b\": 1, \"a\": {\"x\": [], \"y\": {\"z\": true}}}",
        ),
        ("{\"b\":1}", "{\"b\":1,\"a\":{\"x\":[],\"y\":{\"z\":true}}}"),
        (
            "{ \"b\": 1 }",
            "{ \"b\": 1, \"a\": { \"x\": [], \"y\": { \"z\": true } } }",
        ),
    ] {
        assert_eq!(change(text, new.clone()), expected);
    }
}

#[test]
fn an_inserted_member_is_on_one_line_when_its_sibling_is() {
    let text = "{\n  \"layout\": {\n    \"b\": [0, 1],\n    \"a\": [0, 2]\n  }\n}";
    assert_eq!(
        change(
            text,
            json!({"layout": {"b": [0, 1], "a": [0, 2], "c": [3.0, -4.5]}})
        ),
        "{\n  \"layout\": {\n    \"b\": [0, 1],\n    \"a\": [0, 2],\n    \"c\": [3, -4.5]\n  }\n}"
    );
}

#[test]
fn an_inserted_array_of_numbers_is_on_one_line() {
    let text = "{\n  \"steps\": {\n    \"b\": {}\n  }\n}\n";
    let new = json!({
        "steps": {"b": {}},
        "layout": {"build": [240.0, 0.0], "test": [-1.5, 2]},
        "other": [[], ["x", 1]],
    });
    assert_eq!(
        change(text, new),
        r#"{
  "steps": {
    "b": {}
  },
  "layout": {
    "build": [240, 0],
    "test": [-1.5, 2]
  },
  "other": [
    [],
    [
      "x",
      1
    ]
  ]
}
"#
    );
}

#[test]
fn inserts_into_an_empty_object() {
    let new = json!({"a": {"x": 1, "y": 2}});
    for (text, expected) in [
        (
            "{\n\t\"a\": {}\n}",
            "{\n\t\"a\": {\n\t\t\"x\": 1,\n\t\t\"y\": 2\n\t}\n}",
        ),
        (
            "{\n  \"a\": {\n  }\n}",
            "{\n  \"a\": {\n    \"x\": 1,\n    \"y\": 2\n  }\n}",
        ),
        ("{\"a\": {}}", "{\"a\": {\"x\": 1, \"y\": 2}}"),
        (
            "{}\n",
            "{\n  \"a\": {\n    \"x\": 1,\n    \"y\": 2\n  }\n}\n",
        ),
    ] {
        assert_eq!(change(text, new.clone()), expected);
    }
}

#[test]
fn removes_first_middle_last_and_only_member() {
    let text = "{\n  \"c\": 1,\n  \"a\": 2,\n  \"b\": 3\n}\n";
    for (new, expected) in [
        (json!({"a": 2, "b": 3}), "{\n  \"a\": 2,\n  \"b\": 3\n}\n"),
        (json!({"c": 1, "b": 3}), "{\n  \"c\": 1,\n  \"b\": 3\n}\n"),
        (json!({"c": 1, "a": 2}), "{\n  \"c\": 1,\n  \"a\": 2\n}\n"),
        (json!({"b": 3}), "{\n  \"b\": 3\n}\n"),
        (json!({"c": 1}), "{\n  \"c\": 1\n}\n"),
        (json!({"a": 2}), "{\n  \"a\": 2\n}\n"),
        (json!({}), "{}\n"),
        // Removing and inserting together.
        (json!({"c": 1, "d": 4}), "{\n  \"c\": 1,\n  \"d\": 4\n}\n"),
        (json!({"d": 4}), "{\n  \"d\": 4\n}\n"),
    ] {
        assert_eq!(change(text, new), expected);
    }
    assert_eq!(
        change("{\"a\": 1, \"b\": 2}", json!({"b": 2})),
        "{\"b\": 2}"
    );
    // The line break belongs to `c`, which stays where it is.
    assert_eq!(
        change("{\"a\":1, \"b\":2,\n \"c\":3}", json!({"a": 1, "c": 3})),
        "{\"a\":1,\n \"c\":3}"
    );
}

#[test]
fn renames_a_key_in_place() {
    let text = "{\n  \"steps\": {\n    \"b\" : {\"n\": 1},\n    \"a\": {\"n\": 2}\n  }\n}";
    let old = value(text);
    let new = json!({"steps": {"z": {"n": 5}, "a": {"n": 2}}});
    assert_eq!(
        splice(text, &old, &new, &[rename(&["steps"], "b", "z")]).unwrap(),
        "{\n  \"steps\": {\n    \"z\" : {\"n\": 5},\n    \"a\": {\"n\": 2}\n  }\n}"
    );
    // Paths use the old keys, also below a renamed member; names may swap.
    let new = json!({"steps": {"a": {"m": 1}, "b": {"n": 2}}});
    let renames = [
        rename(&["steps"], "b", "a"),
        rename(&["steps"], "a", "b"),
        rename(&["steps", "b"], "n", "m"),
    ];
    assert_eq!(
        splice(text, &old, &new, &renames).unwrap(),
        "{\n  \"steps\": {\n    \"a\" : {\"m\": 1},\n    \"b\": {\"n\": 2}\n  }\n}"
    );
}

#[test]
fn a_rename_of_something_absent_changes_nothing_else() {
    let text = "{\"a\": 1}";
    let renames = [
        rename(&["no"], "x", "y"),
        rename(&[], "x", "y"),
        rename(&["a"], "x", "y"),
    ];
    assert_eq!(
        splice(text, &value(text), &json!({"a": 2}), &renames).unwrap(),
        "{\"a\": 2}"
    );
}

#[test]
fn a_rename_to_a_key_in_use_is_refused() {
    let text = "{\"a\": 1, \"b\": 2}";
    assert_eq!(
        splice(
            text,
            &value(text),
            &json!({"b": 1}),
            &[rename(&[], "a", "b")]
        ),
        Err(SpliceError::Duplicate("b".into()))
    );
}

#[test]
fn appends_and_removes_array_elements() {
    let text = "{\n  \"l\": [\n    { \"f\":\"a\", \"t\":1 },\n    { \"f\":\"b\", \"t\":2 }\n  ]\n}";
    let (a, b, c) = (
        json!({"f": "a", "t": 1}),
        json!({"f": "b", "t": 2}),
        json!({"f": "c", "t": 3}),
    );
    let (ta, tb, tc) = (
        "{ \"f\":\"a\", \"t\":1 }",
        "{ \"f\":\"b\", \"t\":2 }",
        "{ \"f\":\"c\", \"t\":3 }",
    );
    let lines = |items: &[&str]| format!("{{\n  \"l\": [\n    {}\n  ]\n}}", items.join(",\n    "));
    for (new, expected) in [
        (json!([a, b, c]), lines(&[ta, tb, tc])),
        (json!([c, a, b]), lines(&[tc, ta, tb])),
        (json!([a, c, b]), lines(&[ta, tc, tb])),
        (json!([b]), lines(&[tb])),
        (json!([a]), lines(&[ta])),
        (
            json!([a, {"f": "b", "t": 9}]),
            lines(&[ta, "{ \"f\":\"b\", \"t\":9 }"]),
        ),
        (json!([c]), lines(&[tc])),
        (json!([]), "{\n  \"l\": []\n}".to_string()),
    ] {
        assert_eq!(change(text, json!({ "l": new })), expected);
    }
    assert_eq!(change("[1, 2, 3, 4]", json!([1, 4])), "[1, 4]");
    assert_eq!(
        change("{\n  \"l\": []\n}", json!({"l": [1, 2]})),
        "{\n  \"l\": [\n    1,\n    2\n  ]\n}"
    );
}

#[test]
fn elements_equal_at_both_ends_are_counted_once() {
    assert_eq!(change("[1,  1]", json!([1, 1, 1])), "[1,  1,  1]");
    assert_eq!(change("[1,  1,   1]", json!([1, 1])), "[1,  1]");
    assert_eq!(change("[1, 2,  1]", json!([1])), "[1]");
    assert_eq!(change("[1]", json!([1, 2, 1])), "[1, 2, 1]");
}

#[test]
fn equal_numbers_are_unchanged() {
    // The model reads positions as `f64`, so the text's `0` comes back as `0.0`.
    let text = "{\"p\": [0, 1.50, 1e2, 9007199254740993], \"n\": 1}";
    let p = json!([0.0, 1.5, 100.0, 9_007_199_254_740_992.0]);
    let new = json!({"p": p, "n": 2.0});
    assert_eq!(
        splice(text, &json!({"p": p, "n": 1}), &new, &[]).unwrap(),
        "{\"p\": [0, 1.50, 1e2, 9007199254740993], \"n\": 2}"
    );
    assert_eq!(change("[0, 1]", json!([0.0, 1.0])), "[0, 1]");
    // Whole numbers are compared exactly, not as floating point.
    assert_eq!(
        change("[9007199254740993]", json!([9_007_199_254_740_992_u64])),
        "[9007199254740992]"
    );
}

#[test]
fn omitted_defaults_stay_omitted() {
    let text = "{\"steps\": [{\"id\": 1}], \"n\": 1}";
    let old = json!({"steps": [{"id": 1, "d": 0}], "n": 1, "limits": {"a": 1, "b": 2}});
    let new = json!({"steps": [{"id": 5, "d": 0}], "n": 2, "limits": {"a": 1, "b": 2}});
    assert_eq!(
        splice(text, &old, &new, &[]).unwrap(),
        "{\"steps\": [{\"id\": 5}], \"n\": 2}"
    );
}

#[test]
fn inserts_only_the_changed_limit() {
    let old = json!({"n": 1, "limits": {"minutes": 240, "parallel": 4, "starts": 50}});
    let new = json!({"n": 1, "limits": {"minutes": 240, "parallel": 8, "starts": 50}});
    for (text, expected) in [
        (
            "{\n  \"n\": 1\n}",
            "{\n  \"n\": 1,\n  \"limits\": {\n    \"parallel\": 8\n  }\n}",
        ),
        (
            "{\"limits\": {\"minutes\": 240}, \"n\": 1}",
            "{\"limits\": {\"minutes\": 240, \"parallel\": 8}, \"n\": 1}",
        ),
    ] {
        assert_eq!(splice(text, &old, &new, &[]).unwrap(), expected);
    }
}

#[test]
fn empty_members_the_model_drops_are_kept_or_replaced() {
    // An empty map or an absent option is not serialized, so `old` lacks it.
    let text = "{\"model\": null, \"links\": [], \"roles\": {}, \"n\": 1}";
    assert_eq!(
        splice(text, &json!({"n": 1}), &json!({"n": 2, "model": "m"}), &[]).unwrap(),
        "{\"model\": \"m\", \"links\": [], \"roles\": {}, \"n\": 2}"
    );
}

#[test]
fn an_explicit_empty_member_is_replaced_not_repeated() {
    let text = "{\n  \"c\": {\n    \"run\": null,\n    \"type\": \"check\"\n  }\n}\n";
    let old = json!({"c": {"type": "check"}});
    let new = json!({"c": {"type": "check", "run": "make"}});
    assert_eq!(
        splice(text, &old, &new, &[]).unwrap(),
        "{\n  \"c\": {\n    \"run\": \"make\",\n    \"type\": \"check\"\n  }\n}\n"
    );
}

#[test]
fn quotes_braces_and_escapes_inside_strings() {
    let text = r#"{"a": "}\"],{\\", "b\"}": "\\\"", "c": [ "]\\" , 1]}"#;
    assert_eq!(
        change(
            text,
            json!({"a": "}\"],{\\", "b\"}": "\"{\\", "c": ["]\\", 2]})
        ),
        r#"{"a": "}\"],{\\", "b\"}": "\"{\\", "c": [ "]\\" , 2]}"#
    );
}

#[test]
fn escaped_key_is_found() {
    let text = r#"{"\u0061": 1, "b": 2}"#;
    assert_eq!(
        change(text, json!({"a": 3, "b": 2})),
        r#"{"\u0061": 3, "b": 2}"#
    );
}

#[test]
fn duplicate_key_is_refused() {
    let text = r#"{"o": {"a": 1, "\u0061": 2}, "n": 1}"#;
    assert_eq!(
        splice(text, &value(text), &json!({"o": {"a": 3}, "n": 1}), &[]),
        Err(SpliceError::Duplicate("a".into()))
    );
    assert_eq!(
        splice(
            text,
            &value(text),
            &json!({"o": {"z": 2}, "n": 1}),
            &[rename(&["o"], "a", "z")]
        ),
        Err(SpliceError::Duplicate("a".into()))
    );
    // An object that does not have to change is left alone.
    assert_eq!(
        change(text, json!({"o": {"a": 2}, "n": 2})),
        r#"{"o": {"a": 1, "\u0061": 2}, "n": 2}"#
    );
}

#[test]
fn deeply_nested_text_does_not_overflow() {
    let nest = |n: usize, inner: &str| format!("{}{inner}{}", "[".repeat(n), "]".repeat(n));
    let deepest = (1..1000)
        .take_while(|n| serde_json::from_str::<Value>(&nest(*n, "1")).is_ok())
        .last()
        .unwrap();
    assert!(deepest > 100);
    let (text, expected) = (nest(deepest, "1"), nest(deepest, "2"));
    assert_eq!(change(&text, value(&expected)), expected);

    let too_deep = nest(100_000, "1");
    assert!(matches!(
        splice(&too_deep, &json!(1), &json!(2), &[]),
        Err(SpliceError::Syntax { .. })
    ));
}

#[test]
fn syntax_error_gives_its_byte_offset() {
    for (text, offset) in [
        ("{\"a\": x}", 6),
        ("\u{feff}{\n  \"\u{e9}\": 1,\n  x}", 18),
        ("{\"a\": 1} x", 9),
        ("", 0),
        ("{\"a\": 1", 7),
    ] {
        assert_eq!(
            splice(text, &json!({}), &json!({}), &[]),
            Err(SpliceError::Syntax { offset }),
            "{text:?}"
        );
    }
}

#[test]
fn a_text_that_is_not_old_is_refused() {
    for text in ["{\"a\": 7, \"b\": 1}", "{\"a\": 1, \"b\": 1, \"c\": 5}"] {
        assert_eq!(
            splice(
                text,
                &json!({"a": 1, "b": 1}),
                &json!({"a": 1, "b": 2}),
                &[]
            ),
            Err(SpliceError::NotAsExpected)
        );
    }
}

/// A small seeded generator (SplitMix64), so a failure can be repeated.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % n as u64) as usize
    }

    fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len())]
    }

    fn key(&mut self) -> String {
        self.pick(&["a", "b", "c", "d", "\u{e9}", "q\"}", "\\", "", "a,"])
            .into()
    }

    fn value(&mut self, depth: usize) -> Value {
        match self.below(if depth == 0 { 5 } else { 9 }) {
            0 => Value::Null,
            1 => json!(self.below(2) == 0),
            2 => json!(self.below(4) as i64 - 1),
            3 => json!(self.below(4) as f64 + 0.5),
            4 => json!(self.pick(&["", "x", "]}", "\"", "\\", "\u{1f600}\n", ",:"])),
            5 | 6 => (0..self.below(5)).map(|_| self.value(depth - 1)).collect(),
            _ => Value::Object(self.object(depth)),
        }
    }

    fn object(&mut self, depth: usize) -> Map<String, Value> {
        (0..self.below(5))
            .map(|_| (self.key(), self.value(depth - 1)))
            .collect()
    }

    /// `value` with a few parts changed, added or removed.
    fn changed(&mut self, value: &Value, depth: usize) -> Value {
        match value {
            Value::Object(old) if self.below(8) > 0 => {
                let mut map = old.clone();
                for (key, value) in old {
                    match self.below(6) {
                        0 => drop(map.remove(key)),
                        1 | 2 => {
                            let v = self.changed(value, depth.saturating_sub(1));
                            map.insert(key.clone(), v);
                        }
                        _ => {}
                    }
                }
                if self.below(3) == 0 {
                    map.insert(self.key(), self.value(depth.saturating_sub(1)));
                }
                Value::Object(map)
            }
            Value::Array(items) if self.below(8) > 0 => {
                let mut items = items.clone();
                for _ in 0..self.below(3) {
                    let at = self.below(items.len() + 1);
                    if at < items.len() && self.below(2) == 0 {
                        items.remove(at);
                    } else {
                        items.insert(at, self.value(depth.saturating_sub(1)));
                    }
                }
                Value::Array(items)
            }
            _ => self.value(depth),
        }
    }

    fn space(&mut self) -> &'static str {
        self.pick(&["", "", " ", "  ", "\n", "\n  ", "\r\n\t", "\t", "\n\n    "])
    }

    /// `value` as a text in random key order and spacing.
    fn text(&mut self, value: &Value) -> Text {
        let mut members = Vec::new();
        let (open, close) = match value {
            Value::Object(map) => {
                let mut left: Vec<_> = map.iter().collect();
                while !left.is_empty() {
                    let (key, v) = left.swap_remove(self.below(left.len()));
                    let inner = self.text(v);
                    let head = format!(
                        "{}{}:{}",
                        Value::from(key.as_str()),
                        self.space(),
                        self.space()
                    );
                    members.push((Some((key.clone(), head)), inner));
                }
                ('{', '}')
            }
            Value::Array(items) => {
                members.extend(items.iter().map(|v| (None, self.text(v))));
                ('[', ']')
            }
            _ => {
                return Text {
                    raw: value.to_string(),
                    members,
                };
            }
        };
        let mut raw = String::from(open);
        for (i, (key, inner)) in members.iter().enumerate() {
            if i > 0 {
                raw.push(',');
            }
            raw += self.space();
            raw += key.as_ref().map_or("", |(_, head)| head);
            raw += &inner.raw;
            raw += self.space();
        }
        raw.push(close);
        Text { raw, members }
    }
}

/// A text with the texts of its parts, in the order of the text.
struct Text {
    raw: String,
    members: Vec<(Option<(String, String)>, Self)>,
}

/// Append the exact text of each member that `old` and `new` agree on.
fn unchanged(text: &Text, old: &Value, new: &Value, found: &mut Vec<String>) {
    let (Value::Object(old), Value::Object(new)) = (old, new) else {
        return;
    };
    for (key, inner) in &text.members {
        let (key, head) = key.as_ref().unwrap();
        match new.get(key) {
            Some(v) if *v == old[key] => found.push(format!("{head}{}", inner.raw)),
            Some(v) => unchanged(inner, &old[key], v, found),
            None => {}
        }
    }
}

#[test]
fn random_changes_give_the_expected_value() {
    let (mut changed, mut kept) = (0, 0);
    for seed in 0..2000 {
        let mut random = Random(seed);
        let mut old = Value::Object(random.object(4));
        let mut new = random.changed(&old, 4);
        let text = random.text(&old);
        let expected = new.clone();
        // Half of the texts leave out a default that `old` and `new` have.
        if random.below(2) == 0 && new.is_object() {
            old["omitted"] = json!({"x": [1]});
            new["omitted"] = json!({"x": [1]});
        }
        let result = splice(&text.raw, &old, &new, &[])
            .unwrap_or_else(|e| panic!("seed {seed}: {e}\n{}\n{new}", text.raw));
        assert_eq!(
            value(&result),
            expected,
            "seed {seed}\n{}\n{result}",
            text.raw
        );

        let mut parts = Vec::new();
        unchanged(&text, &old, &new, &mut parts);
        let mut rest = result.as_str();
        for part in &parts {
            let at = rest
                .find(part.as_str())
                .unwrap_or_else(|| panic!("seed {seed}: lost {part:?}\n{}\n{result}", text.raw));
            rest = &rest[at + part.len()..];
        }
        changed += usize::from(result != text.raw);
        kept += parts.len();
    }
    // The generator must really produce both changes and unchanged members.
    assert!(
        changed > 1000 && kept > 1000,
        "{changed} changed, {kept} kept"
    );
}
