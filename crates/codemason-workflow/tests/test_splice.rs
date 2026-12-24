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
        "{\n  \"l\": [1, 2]\n}"
    );
    assert_eq!(
        change("{\n  \"l\": []\n}", json!({"l": ["x", 2]})),
        "{\n  \"l\": [\n    \"x\",\n    2\n  ]\n}"
    );
}

#[test]
fn separated_array_elements_are_removed_or_added_alone() {
    let all = r#"{
  "links": [
    {"from": "a", "to": "x"},
    {"to": "c", "from": "b", "when": null},
    {"from": "x", "to": "c"},
    { "from":"c",   "to":"d" },
    {"from": "d", "to": "x"}
  ]
}
"#;
    let some = r#"{
  "links": [
    {"to": "c", "from": "b", "when": null},
    { "from":"c",   "to":"d" }
  ]
}
"#;
    let link = |from: &str, to: &str| json!({"from": from, "to": to});
    let all_links = json!({"links": [
        link("a", "x"), link("b", "c"), link("x", "c"), link("c", "d"), link("d", "x"),
    ]});
    let some_links = json!({"links": [link("b", "c"), link("c", "d")]});
    assert_eq!(splice(all, &all_links, &some_links, &[]).unwrap(), some);
    // Added elements are written in the style of the first link in the list.
    assert_eq!(splice(some, &some_links, &all_links, &[]).unwrap(), all);
    // A default that a kept element leaves out stays out.
    let with_default =
        |ids: &[i32]| -> Value { ids.iter().map(|id| json!({"id": id, "d": 0})).collect() };
    assert_eq!(
        splice(
            "[{\"id\":1}, {\"id\": 2}, {\"id\":3},  {\"id\" :4}]",
            &with_default(&[1, 2, 3, 4]),
            &with_default(&[2, 4]),
            &[]
        )
        .unwrap(),
        "[{\"id\": 2},  {\"id\" :4}]"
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
        ("{\"a\": \"\u{e9}0\" \u{e9}}", 12),
        ("{\"a\": \"\\\u{e9}\"}", 8),
        ("", 0),
        ("{\"a\": 1", 7),
    ] {
        assert_eq!(
            splice(text, &json!({}), &json!({}), &[]),
            Err(SpliceError::Syntax { offset }),
            "{text:?}"
        );
    }
    // Wherever the error is, its offset is the start of a character or the end.
    let text = "\u{feff}{\n \"\u{e9}\": \"\u{e9}0\u{1f600}\"}";
    let places = text.char_indices().map(|(at, _)| at).chain([text.len()]);
    for (at, wrong) in places.flat_map(|at| {
        [
            "\u{e9}",
            "\u{1}",
            "}",
            "1\u{e9}",
            "tr\u{e9}",
            "\\\u{e9}",
            "\\u\u{e9}0",
            "\\u0\u{e9}",
            "\\u00\u{e9}",
            "\\u000\u{e9}",
            "\\ud800\u{e9}",
            "\\ud800\\u\u{e9}0",
        ]
        .map(|w| (at, w))
    }) {
        let broken = format!("{}{wrong}{}", &text[..at], &text[at..]);
        for broken in [broken.as_str(), &broken[..at + wrong.len()]] {
            if let Err(SpliceError::Syntax { offset }) = splice(broken, &json!({}), &json!({}), &[])
            {
                assert!(broken.is_char_boundary(offset), "{offset} in {broken:?}");
            }
        }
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
            5 | 6 => (0..self.below(7)).map(|_| self.value(depth - 1)).collect(),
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
                for _ in 0..self.below(4) {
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

    /// Up to two renames in `value`, sometimes two members that swap names.
    fn renames(&mut self, value: &Value) -> Vec<Rename> {
        let mut found = Vec::new();
        members(value, &mut Vec::new(), &mut found);
        let mut renames: Vec<Rename> = Vec::new();
        for to in ["r0", "r1"] {
            if !found.is_empty() && self.below(2) == 0 {
                let (path, from) = found.swap_remove(self.below(found.len()));
                let to = to.into();
                renames.push(Rename { path, from, to });
            }
        }
        if let [a, b] = renames.as_mut_slice()
            && a.path == b.path
            && self.below(2) == 0
        {
            (a.to, b.to) = (b.from.clone(), a.from.clone());
        }
        renames
    }

    /// `value` as a text in random key order and spacing. Members that have
    /// their default are sometimes left out.
    fn text(&mut self, value: &Value) -> Text {
        self.text_of(value, None)
    }

    /// As `text`; `defaults` are those of the members of `value`.
    fn text_of(&mut self, value: &Value, defaults: Option<&Value>) -> Text {
        let every = json!({ "dflt": default_member() });
        let defaults = defaults.unwrap_or(&every);
        let mut members = Vec::new();
        let (open, close) = match value {
            Value::Object(map) => {
                let mut left: Vec<_> = map.iter().collect();
                while !left.is_empty() {
                    let (key, v) = left.swap_remove(self.below(left.len()));
                    if defaults.get(key) == Some(v) && self.below(2) == 0 {
                        continue;
                    }
                    let inner = self.text_of(v, defaults.get(key).filter(|_| key == "dflt"));
                    let colon = format!("{}:{}", self.space(), self.space());
                    members.push((Some((key.clone(), colon)), inner));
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
            if let Some((key, colon)) = key {
                raw += &format!("{}{colon}", Value::from(key.as_str()));
            }
            raw += &inner.raw;
            raw += self.space();
        }
        raw.push(close);
        Text { raw, members }
    }
}

/// The value of the member `dflt`, which every random object has by default,
/// as a workflow has `limits`.
fn default_member() -> Value {
    json!({"p": 1, "q": [2]})
}

/// `value` with every default that it leaves out, as the model would read it.
fn with_defaults(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut map: Map<String, Value> = map
                .iter()
                .map(|(key, v)| {
                    let is_default = key == "dflt";
                    (
                        key.clone(),
                        if is_default {
                            v.clone()
                        } else {
                            with_defaults(v)
                        },
                    )
                })
                .collect();
            let member = map.entry("dflt").or_insert_with(default_member);
            if let Value::Object(member) = member {
                for (key, v) in default_member().as_object().unwrap() {
                    member.entry(key.as_str()).or_insert_with(|| v.clone());
                }
            }
            Value::Object(map)
        }
        Value::Array(items) => items.iter().map(with_defaults).collect(),
        _ => value.clone(),
    }
}

/// Every member that can be renamed, as the path of its object and its key.
fn members(value: &Value, path: &mut Vec<String>, found: &mut Vec<(Vec<String>, String)>) {
    for (key, v) in value.as_object().into_iter().flatten() {
        if key != "dflt" {
            found.push((path.clone(), key.clone()));
            path.push(key.clone());
            members(v, path, found);
            path.pop();
        }
    }
}

/// The key that the member `key` of the object at `path` gets.
fn new_key<'a>(renames: &'a [Rename], path: &[String], key: &'a str) -> &'a str {
    renames
        .iter()
        .find(|r| r.path == path && r.from == key)
        .map_or(key, |r| &r.to)
}

fn with_renames(value: &Value, renames: &[Rename], path: &mut Vec<String>) -> Value {
    let Value::Object(map) = value else {
        return value.clone();
    };
    map.iter()
        .map(|(key, v)| {
            path.push(key.clone());
            let v = with_renames(v, renames, path);
            path.pop();
            (new_key(renames, path, key).to_string(), v)
        })
        .collect()
}

/// A text with the texts of its parts, in the order of the text. A member has
/// its key and the colon with the space around it.
struct Text {
    raw: String,
    members: Vec<(Option<(String, String)>, Self)>,
}

/// Whether `part` is `whole` with elements left out.
fn is_subsequence(part: &[Value], whole: &[Value]) -> bool {
    let mut whole = whole.iter();
    part.iter().all(|p| whole.any(|w| w == p))
}

/// What a change must leave as it was written.
struct Kept<'a> {
    renames: &'a [Rename],
    /// The exact texts, in the order of the text.
    parts: Vec<String>,
    /// How many of them are elements of an array that did change.
    elements: usize,
}

impl Kept<'_> {
    /// Find the parts of `text` that `old`, with its renames made, and `new`
    /// agree on. `path` leads to `text` by the old keys.
    fn find(&mut self, text: &Text, old: &Value, new: &Value, path: &mut Vec<String>) {
        match (old, new) {
            (Value::Object(old), Value::Object(new)) => {
                for (key, inner) in &text.members {
                    let (key, colon) = key.as_ref().unwrap();
                    let to = new_key(self.renames, path, key);
                    let Some(value) = new.get(to) else {
                        continue;
                    };
                    path.push(key.clone());
                    let renamed_inside = self.renames.iter().any(|r| r.path.starts_with(path));
                    if *value == old[to] && !renamed_inside {
                        let key = Value::from(to);
                        self.parts.push(format!("{key}{colon}{}", inner.raw));
                    } else {
                        self.find(inner, &old[to], value, path);
                    }
                    path.pop();
                }
            }
            (Value::Array(old), Value::Array(new)) if old != new => {
                // Of equal elements either could be the one that was removed.
                let distinct = (1..old.len()).all(|i| !old[..i].contains(&old[i]));
                let only_removed = distinct && is_subsequence(new, old);
                if only_removed || is_subsequence(old, new) {
                    for ((_, inner), v) in text.members.iter().zip(old) {
                        if new.contains(v) {
                            self.parts.push(inner.raw.clone());
                            self.elements += 1;
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

#[test]
fn random_changes_give_the_expected_value() {
    let (mut changed, mut parts, mut elements, mut renamed) = (0, 0, 0, 0);
    for seed in 0..2000 {
        let mut random = Random(seed);
        let old = with_defaults(&Value::Object(random.object(4)));
        let renames = random.renames(&old);
        let old_renamed = with_renames(&old, &renames, &mut Vec::new());
        let new = with_defaults(&random.changed(&old_renamed, 4));
        let text = random.text(&old);
        let result = splice(&text.raw, &old, &new, &renames)
            .unwrap_or_else(|e| panic!("seed {seed}: {e}\n{}\n{new}\n{renames:?}", text.raw));
        assert_eq!(
            with_defaults(&value(&result)),
            new,
            "seed {seed}\n{}\n{result}",
            text.raw
        );

        let mut kept = Kept {
            renames: &renames,
            parts: Vec::new(),
            elements: 0,
        };
        kept.find(&text, &old_renamed, &new, &mut Vec::new());
        let mut rest = result.as_str();
        for part in &kept.parts {
            let at = rest.find(part.as_str()).unwrap_or_else(|| {
                panic!(
                    "seed {seed}: lost {part:?}\n{}\n{result}\n{renames:?}",
                    text.raw
                )
            });
            rest = &rest[at + part.len()..];
        }
        changed += usize::from(result != text.raw);
        parts += kept.parts.len();
        elements += kept.elements;
        renamed += renames.len();
    }
    // The generator must really produce each kind of change.
    assert!(
        changed > 1000 && parts > 1000 && elements > 200 && renamed > 1000,
        "{changed} changed, {parts} parts and {elements} elements kept, {renamed} renamed"
    );
}
