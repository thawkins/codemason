//! Change part of a JSON text and leave the rest as it was written.
//!
//! People keep workflow files in git and lay them out by hand, so an editor
//! must not reorder or reformat what it did not change. [`splice`] finds where
//! each value is in the text, compares the old value with the new one, and
//! replaces only the ranges that differ. The result is parsed again and refused
//! unless it has the new value. Dependencies: `serde_json`, `thiserror`.

use std::collections::BTreeSet;
use std::ops::Range;

use serde_json::{Map, Number, Value};

/// A member that keeps its place in the text under another key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rename {
    /// Keys that lead from the root to the object, as they are in the old text.
    pub path: Vec<String>,
    /// The key in the old text.
    pub from: String,
    /// The key in the new text.
    pub to: String,
}

/// Why a text could not be changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SpliceError {
    /// The text is not JSON.
    #[error("invalid JSON at byte {offset}")]
    Syntax {
        /// Byte offset of the error in the text.
        offset: usize,
    },
    /// An object that has to change holds this key twice, or would.
    #[error("the key `{0}` occurs twice")]
    Duplicate(String),
    /// The changed text does not have the new value.
    #[error("the change could not be made safely")]
    NotAsExpected,
}

/// Change `text`, whose value is `old`, so that its value becomes `new`.
///
/// Everything outside the changed values is copied byte for byte. `text` may
/// lack members that `old` has: those are defaults, and they stay out of the
/// text while `old` and `new` agree on them. It may also hold empty members
/// (`null`, `""`, `[]`, `{}`) that `old` lacks; those stay as they are. Each of
/// `renames` keeps a member in its place; one that the text lacks is ignored.
///
/// # Errors
/// [`SpliceError::Syntax`] when `text` is not JSON, [`SpliceError::Duplicate`]
/// when an object that has to change has a repeated key, and
/// [`SpliceError::NotAsExpected`] when the result would not have the value `new`.
pub fn splice(
    text: &str,
    old: &Value,
    new: &Value,
    renames: &[Rename],
) -> Result<String, SpliceError> {
    let mut root = scan(text)?;
    let renames: Vec<&Rename> = renames
        .iter()
        .filter(|r| r.from != r.to && root.rename(r))
        .collect();
    let old = renamed(old, &renames, &mut Vec::new());

    let mut splicer = Splicer {
        text,
        root: &root,
        newline: if text.split('\n').next().is_some_and(|l| l.ends_with('\r')) {
            "\r\n"
        } else {
            "\n"
        },
        edits: Vec::new(),
    };
    let whole = Place {
        lines: Some(String::new()),
        between: ", ".into(),
        style: Style::default(),
    };
    splicer.change(&root, Some(&old), new, &whole)?;
    let result = splicer.finish()?;

    let value = parse(&result).map_err(|_| SpliceError::NotAsExpected)?;
    if stands_for(&value, new, Some(&old)) {
        Ok(result)
    } else {
        Err(SpliceError::NotAsExpected)
    }
}

// ---- Finding the values in the text ----

/// A value and where it is in the text.
struct Node {
    span: Range<usize>,
    kind: Kind,
    /// A member of this value, at any depth, gets another key.
    has_rename: bool,
}

enum Kind {
    Object(Vec<Member>),
    Array(Vec<Node>),
    Scalar,
}

struct Member {
    key: String,
    key_span: Range<usize>,
    renamed: Option<String>,
    value: Node,
}

impl Member {
    /// The key this member has in the new text.
    fn new_key(&self) -> &str {
        self.renamed.as_deref().unwrap_or(&self.key)
    }

    fn span(&self) -> Range<usize> {
        self.key_span.start..self.value.span.end
    }
}

impl Node {
    /// Mark the member that `rename` names; false when there is none.
    fn rename(&mut self, rename: &Rename) -> bool {
        self.rename_below(&rename.path, rename)
    }

    fn rename_below(&mut self, path: &[String], rename: &Rename) -> bool {
        let Kind::Object(members) = &mut self.kind else {
            return false;
        };
        let key = path.first().unwrap_or(&rename.from);
        let Some(member) = members.iter_mut().find(|m| m.key == *key) else {
            return false;
        };
        let found = match path {
            [] => {
                member.renamed = Some(rename.to.clone());
                true
            }
            [_, rest @ ..] => member.value.rename_below(rest, rename),
        };
        self.has_rename |= found;
        found
    }

    /// The spans of the members or elements.
    fn item_spans(&self) -> Vec<Range<usize>> {
        match &self.kind {
            Kind::Object(members) => members.iter().map(Member::span).collect(),
            Kind::Array(items) => items.iter().map(|n| n.span.clone()).collect(),
            Kind::Scalar => Vec::new(),
        }
    }

    fn children(&self) -> Vec<&Self> {
        match &self.kind {
            Kind::Object(members) => members.iter().map(|m| &m.value).collect(),
            Kind::Array(items) => items.iter().collect(),
            Kind::Scalar => Vec::new(),
        }
    }
}

/// `text` without its byte-order mark, which `serde_json` does not accept.
fn without_mark(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

fn parse(text: &str) -> serde_json::Result<Value> {
    serde_json::from_str(without_mark(text))
}

/// Locate every value in `text`.
///
/// `serde_json` checks the text first. That leaves the scanner only valid JSON
/// to read, no deeper than `serde_json` allows, so its recursion is bounded.
fn scan(text: &str) -> Result<Node, SpliceError> {
    let start = text.len() - without_mark(text).len();
    parse(text).map_err(|e| SpliceError::Syntax {
        offset: error_offset(text, &e),
    })?;
    let mut scanner = Scanner { text, at: start };
    scanner
        .value()
        .ok_or(SpliceError::Syntax { offset: scanner.at })
}

/// The byte offset of the line and column that `error` gives.
fn error_offset(text: &str, error: &serde_json::Error) -> usize {
    if error.is_eof() {
        return text.len();
    }
    let body = without_mark(text);
    let line_start: usize = body
        .split_inclusive('\n')
        .take(error.line().saturating_sub(1))
        .map(str::len)
        .sum();
    let offset = line_start + error.column().saturating_sub(1);
    // `serde_json` counts bytes, and can stop inside a character.
    text.floor_char_boundary(text.len() - body.len() + offset)
}

/// Reads JSON that is known to be valid; `None` would mean that it is not.
struct Scanner<'a> {
    text: &'a str,
    at: usize,
}

impl Scanner<'_> {
    /// The next byte that is not white space.
    fn peek(&mut self) -> Option<u8> {
        let rest = self.text.as_bytes().get(self.at..)?;
        self.at += rest.iter().position(|b| !b.is_ascii_whitespace())?;
        self.text.as_bytes().get(self.at).copied()
    }

    /// Skip `byte` if it comes next.
    fn skip(&mut self, byte: u8) -> bool {
        let found = self.peek() == Some(byte);
        self.at += usize::from(found);
        found
    }

    fn value(&mut self) -> Option<Node> {
        let first = self.peek()?;
        let start = self.at;
        let kind = match first {
            b'{' => {
                self.at += 1;
                let mut members = Vec::new();
                while !self.skip(b'}') {
                    self.peek()?;
                    let key_span = self.string()?;
                    let key = serde_json::from_str(self.text.get(key_span.clone())?).ok()?;
                    self.skip(b':').then_some(())?;
                    members.push(Member {
                        key,
                        key_span,
                        renamed: None,
                        value: self.value()?,
                    });
                    self.skip(b',');
                }
                Kind::Object(members)
            }
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                while !self.skip(b']') {
                    items.push(self.value()?);
                    self.skip(b',');
                }
                Kind::Array(items)
            }
            b'"' => {
                self.string()?;
                Kind::Scalar
            }
            _ => {
                let rest = &self.text.as_bytes()[start..];
                self.at += rest
                    .iter()
                    .position(|b| b.is_ascii_whitespace() || b",]}".contains(b))
                    .unwrap_or(rest.len());
                Kind::Scalar
            }
        };
        Some(Node {
            span: start..self.at,
            kind,
            has_rename: false,
        })
    }

    /// The span of the string that starts here, with its quotes.
    fn string(&mut self) -> Option<Range<usize>> {
        let start = self.at;
        let mut bytes = self.text.as_bytes().iter().enumerate().skip(start + 1);
        while let Some((at, byte)) = bytes.next() {
            match byte {
                b'\\' => drop(bytes.next()),
                b'"' => {
                    self.at = at + 1;
                    return Some(start..self.at);
                }
                _ => {}
            }
        }
        None
    }
}

// ---- Comparing values ----

/// `value` with the members that `renames` name under their new keys.
fn renamed(value: &Value, renames: &[&Rename], path: &mut Vec<String>) -> Value {
    let Value::Object(map) = value else {
        return value.clone();
    };
    if renames.is_empty() {
        return value.clone();
    }
    let mut result = Map::new();
    for (key, member) in map {
        // The last rename of a key wins, as it does in the scanned text.
        let to = renames
            .iter()
            .rfind(|r| r.path == *path && r.from == *key)
            .map_or(key, |r| &r.to);
        path.push(key.clone());
        result.insert(to.clone(), renamed(member, renames, path));
        path.pop();
    }
    Value::Object(result)
}

/// Whether two numbers are the same number, however they are written.
fn same_number(a: &Number, b: &Number) -> bool {
    let whole = |n: &Number| n.as_i64().map(i128::from).or(n.as_u64().map(i128::from));
    match (whole(a), whole(b)) {
        (Some(a), Some(b)) => a == b,
        // At least one is an `f64`. The model may have read the other as one.
        _ => a.as_f64() == b.as_f64(),
    }
}

/// Whether two values are equal, with `1` equal to `1.0`.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => same_number(a, b),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().all(|(k, a)| b.get(k).is_some_and(|b| same(a, b)))
        }
        _ => a == b,
    }
}

/// For each element of `new`, the index of the element of `old` it comes from,
/// or `None` when it was added. The indices only go up.
///
/// The equal elements at both ends belong together. If the elements between them
/// were only removed or only added, so do the ones that are left; otherwise they
/// are paired by position, which keeps the layout of an element that changed.
fn origins(old: &[Value], new: &[Value]) -> Vec<Option<usize>> {
    let equal = |(a, b): &(&Value, &Value)| same(a, b);
    let start = old.iter().zip(new).take_while(equal).count();
    let end = old[start..]
        .iter()
        .rev()
        .zip(new[start..].iter().rev())
        .take_while(equal)
        .count();
    let old_middle = &old[start..old.len() - end];
    let new_middle = &new[start..new.len() - end];

    let middle: Vec<Option<usize>> = if let Some(kept) = find_all(new_middle, old_middle) {
        kept.into_iter().map(Some).collect()
    } else if let Some(kept) = find_all(old_middle, new_middle) {
        let mut middle = vec![None; new_middle.len()];
        for (i, at) in kept.into_iter().enumerate() {
            middle[at] = Some(i);
        }
        middle
    } else {
        (0..new_middle.len())
            .map(|i| (i < old_middle.len()).then_some(i))
            .collect()
    };

    (0..start)
        .map(Some)
        .chain(middle.into_iter().map(|i| i.map(|i| start + i)))
        .chain((old.len() - end..old.len()).map(Some))
        .collect()
}

/// Where each of `items` is in `list`, in the same order, if all are there.
fn find_all(items: &[Value], list: &[Value]) -> Option<Vec<usize>> {
    let mut rest = list.iter().enumerate();
    items
        .iter()
        .map(|item| rest.find(|(_, other)| same(item, other)).map(|(at, _)| at))
        .collect()
}

/// Whether `value`, read from the changed text, stands for `new`.
///
/// It may lack a member only if `old` already had it with that value (a default)
/// and may have an extra one only if that is empty and `old` lacked it too (one
/// that the model reads but does not write).
fn stands_for(value: &Value, new: &Value, old: Option<&Value>) -> bool {
    match (value, new) {
        (Value::Object(value), Value::Object(new)) => {
            let old_member = |key: &str| old.and_then(|o| o.get(key));
            new.iter().all(|(key, new)| match value.get(key) {
                Some(value) => stands_for(value, new, old_member(key)),
                None => old_member(key).is_some_and(|old| same(old, new)),
            }) && value.iter().all(|(key, value)| {
                new.contains_key(key) || (is_empty(value) && old_member(key).is_none())
            })
        }
        (Value::Array(value), Value::Array(new)) => {
            let old = old.and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
            value.len() == new.len()
                && value
                    .iter()
                    .zip(new)
                    .zip(origins(old, new))
                    .all(|((value, new), from)| {
                        stands_for(value, new, from.and_then(|i| old.get(i)))
                    })
        }
        _ => same(value, new),
    }
}

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(_) | Value::Number(_) => false,
        Value::String(s) => s.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
    }
}

/// What to write for a default that the text left out and that changed: only the
/// members that differ, so that the others stay defaults.
fn changed_part(old: &Value, new: &Value) -> Value {
    match (old, new) {
        (Value::Object(old), Value::Object(new)) if old.keys().all(|k| new.contains_key(k)) => new
            .iter()
            .filter_map(|(key, new)| match old.get(key) {
                Some(old) if same(old, new) => None,
                Some(old) => Some((key.clone(), changed_part(old, new))),
                None => Some((key.clone(), new.clone())),
            })
            .collect(),
        _ => new.clone(),
    }
}

// ---- Writing the difference ----

/// How the text writes things, learned from what is already there.
#[derive(Clone, Default)]
struct Style {
    /// Indent added for each level.
    unit: Option<String>,
    /// The colon after a key, with the spaces around it.
    colon: Option<String>,
    /// Space between two items on one line.
    between: Option<String>,
    /// Space inside the braces of an object on one line.
    object_pad: Option<String>,
    /// Space inside the brackets of an array on one line.
    array_pad: Option<String>,
}

impl Style {
    fn unit(&self) -> &str {
        self.unit.as_deref().unwrap_or("  ")
    }

    fn colon(&self) -> &str {
        self.colon.as_deref().unwrap_or(": ")
    }

    fn between(&self) -> &str {
        // A text that has no space after a colon has none after a comma either.
        let default = if self.colon().ends_with(':') { "" } else { " " };
        self.between.as_deref().unwrap_or(default)
    }

    /// Fill in what is not known yet from `node` and the values in it.
    fn learn(&mut self, text: &str, node: &Node) {
        let spans = node.item_spans();
        if let Some(first) = spans.first() {
            let lead = space_before(text, first.start);
            if let Some((_, indent)) = lead.rsplit_once('\n') {
                let unit = indent.strip_prefix(line_indent(text, node.span.start));
                if let Some(unit) = unit.filter(|u| !u.is_empty()) {
                    self.unit.get_or_insert_with(|| unit.into());
                }
            } else {
                let pad = match node.kind {
                    Kind::Object(_) => &mut self.object_pad,
                    Kind::Array(_) | Kind::Scalar => &mut self.array_pad,
                };
                pad.get_or_insert_with(|| lead.into());
            }
        }
        if let Some(second) = spans.get(1) {
            let space = space_before(text, second.start);
            if !space.contains('\n') {
                self.between.get_or_insert_with(|| space.into());
            }
        }
        if let Kind::Object(members) = &node.kind
            && let Some(first) = members.first()
        {
            let colon = &text[first.key_span.end..first.value.span.start];
            if !colon.contains('\n') {
                self.colon.get_or_insert_with(|| colon.into());
            }
        }
        for child in node.children() {
            self.learn(text, child);
        }
    }
}

/// The white space that ends at `at`.
fn space_before(text: &str, at: usize) -> &str {
    let before = &text[..at];
    &before[before.trim_end_matches([' ', '\t', '\r', '\n']).len()..]
}

/// The indent of the line that `at` is on.
fn line_indent(text: &str, at: usize) -> &str {
    let line = text[..at].rsplit('\n').next().unwrap_or_default();
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// How the items of one object or array are laid out.
struct Place {
    /// The indent of each item when they are on lines of their own.
    lines: Option<String>,
    /// What goes between two items.
    between: String,
    style: Style,
}

struct Splicer<'a> {
    text: &'a str,
    root: &'a Node,
    newline: &'static str,
    /// Replacements in the text; no two overlap.
    edits: Vec<(Range<usize>, String)>,
}

impl Splicer<'_> {
    /// Collect the edits that turn `node`, whose value is `old`, into `new`.
    /// `place` is how the items around `node` are laid out.
    fn change(
        &mut self,
        node: &Node,
        old: Option<&Value>,
        new: &Value,
        place: &Place,
    ) -> Result<(), SpliceError> {
        if !node.has_rename && old.is_some_and(|old| same(old, new)) {
            return Ok(());
        }
        match (&node.kind, old, new) {
            (Kind::Object(members), Some(Value::Object(old)), Value::Object(new)) => {
                self.change_object(node, members, old, new, place)
            }
            (Kind::Array(items), Some(Value::Array(old)), Value::Array(new))
                if items.len() == old.len() && !items.is_empty() =>
            {
                self.change_array(node, items, old, new, place)
            }
            _ => {
                let written = self.write(new, place.lines.as_deref(), &place.style);
                self.edits.push((node.span.clone(), written));
                Ok(())
            }
        }
    }

    fn change_object(
        &mut self,
        node: &Node,
        members: &[Member],
        old: &Map<String, Value>,
        new: &Map<String, Value>,
        around: &Place,
    ) -> Result<(), SpliceError> {
        let (mut keys, mut new_keys) = (BTreeSet::new(), BTreeSet::new());
        for member in members {
            for (seen, key) in [
                (&mut keys, member.key.as_str()),
                (&mut new_keys, member.new_key()),
            ] {
                if !seen.insert(key) {
                    return Err(SpliceError::Duplicate(key.into()));
                }
            }
        }

        let place = self.place(node, around);
        let mut removed = Vec::with_capacity(members.len());
        for member in members {
            let key = member.new_key();
            let value = new.get(key);
            // A member that neither value has is an empty one the model drops.
            removed.push(value.is_none() && old.contains_key(key));
            if let Some(value) = value {
                if member.renamed.is_some() {
                    self.edits
                        .push((member.key_span.clone(), Value::from(key).to_string()));
                }
                self.change(&member.value, old.get(key), value, &place)?;
            }
        }

        let mut inserted = vec![Vec::new(); members.len() + 1];
        let last = &mut inserted[members.len()];
        for (key, value) in new.iter().filter(|(k, _)| !new_keys.contains(k.as_str())) {
            let value = match old.get(key) {
                Some(old) if same(old, value) => continue,
                Some(old) => changed_part(old, value),
                None => value.clone(),
            };
            let written = self.write_item(node, &value, &place);
            let colon = place.style.colon();
            last.push(format!("{}{colon}{written}", Value::from(key.as_str())));
        }
        self.change_items(node, &removed, &inserted, &place);
        Ok(())
    }

    fn change_array(
        &mut self,
        node: &Node,
        items: &[Node],
        old: &[Value],
        new: &[Value],
        around: &Place,
    ) -> Result<(), SpliceError> {
        let place = self.place(node, around);
        let mut removed = vec![true; items.len()];
        let mut inserted = vec![Vec::new(); items.len() + 1];
        let mut next = 0;
        for (value, from) in new.iter().zip(origins(old, new)) {
            if let Some(i) = from {
                self.change(&items[i], old.get(i), value, &place)?;
                removed[i] = false;
                next = i + 1;
            } else {
                inserted[next].push(self.write_item(node, value, &place));
            }
        }
        self.change_items(node, &removed, &inserted, &place);
        Ok(())
    }

    /// Remove the marked items of `node`, and insert `inserted[i]` before item
    /// `i`; the last of `inserted` go after all items.
    fn change_items(
        &mut self,
        node: &Node,
        removed: &[bool],
        inserted: &[Vec<String>],
        place: &Place,
    ) {
        let spans = node.item_spans();
        let separator = format!(",{}", place.between);

        if removed.iter().all(|r| *r) {
            let joined = inserted.concat().join(&separator);
            let inside = node.span.start + 1..node.span.end - 1;
            match (spans.first(), spans.last()) {
                (Some(first), Some(last)) if !joined.is_empty() => {
                    self.edits.push((first.start..last.end, joined));
                }
                (Some(_), Some(_)) => self.edits.push((inside, String::new())),
                _ if joined.is_empty() => {}
                _ => {
                    let written = match &place.lines {
                        Some(_) => {
                            let indent = line_indent(self.text, node.span.start);
                            format!("{}{joined}{}{indent}", place.between, self.newline)
                        }
                        None => joined,
                    };
                    self.edits.push((inside, written));
                }
            }
            return;
        }

        let mut i = 0;
        while i <= spans.len() {
            // `i..end` is a run of removed items, often an empty one.
            let end = i + removed[i..].iter().take_while(|r| **r).count();
            let added = inserted[i..=end].concat();
            if end > i || !added.is_empty() {
                self.edits.push(if i > 0 {
                    // With the comma and the space before each, so that what
                    // follows keeps its own line.
                    let written = added.iter().map(|item| format!("{separator}{item}"));
                    (spans[i - 1].end..spans[end - 1].end, written.collect())
                } else {
                    let written = added.iter().map(|item| format!("{item}{separator}"));
                    (spans[0].start..spans[end].start, written.collect())
                });
            }
            i = end + 1;
        }
    }

    /// How new items of `node` are laid out: as its last item is, or without
    /// one as the items around `node` are.
    fn place(&self, node: &Node, around: &Place) -> Place {
        let mut style = Style::default();
        style.learn(self.text, node);
        style.learn(self.text, self.root);

        let spans = node.item_spans();
        let lines = match spans.last() {
            Some(last) => space_before(self.text, last.start)
                .rsplit_once('\n')
                .map(|(_, indent)| indent.to_string()),
            None => around.lines.as_ref().map(|_| {
                let indent = line_indent(self.text, node.span.start);
                format!("{indent}{}", style.unit())
            }),
        };
        let between = match (&lines, spans.as_slice()) {
            (Some(indent), _) => format!("{}{indent}", self.newline),
            (None, [_, .., last]) => space_before(self.text, last.start).into(),
            (None, _) => style.between().into(),
        };
        Place {
            lines,
            between,
            style,
        }
    }

    /// Write a new item of `node`, on one line if the last such item is.
    fn write_item(&self, node: &Node, value: &Value, place: &Place) -> String {
        let alike = node
            .children()
            .into_iter()
            .rfind(|sibling| match (&sibling.kind, value) {
                (Kind::Object(members), Value::Object(_)) => !members.is_empty(),
                (Kind::Array(items), Value::Array(_)) => !items.is_empty(),
                _ => false,
            });
        let on_one_line = alike.is_some_and(|a| !self.text[a.span.clone()].contains('\n'));
        let indent = place.lines.as_deref().filter(|_| !on_one_line);
        self.write(value, indent, &place.style)
    }

    /// `value` as text: over several lines when it is on a line with `indent`,
    /// otherwise on one line. An array of numbers, such as a step's position, is
    /// always on one line, because it is read as one thing.
    fn write(&self, value: &Value, indent: Option<&str>, style: &Style) -> String {
        let numbers = value
            .as_array()
            .is_some_and(|items| items.iter().all(Value::is_number));
        let indent = indent.filter(|_| !numbers);
        let deeper = indent.map(|indent| format!("{indent}{}", style.unit()));
        let write = |value: &Value| self.write(value, deeper.as_deref(), style);
        let (open, close, pad, items): (_, _, _, Vec<String>) = match value {
            Value::Object(map) if !map.is_empty() => {
                let member = |(key, value): (&String, &Value)| {
                    let key = Value::from(key.as_str());
                    format!("{key}{}{}", style.colon(), write(value))
                };
                (
                    '{',
                    '}',
                    &style.object_pad,
                    map.iter().map(member).collect(),
                )
            }
            Value::Array(items) if !items.is_empty() => (
                '[',
                ']',
                &style.array_pad,
                items.iter().map(write).collect(),
            ),
            Value::Number(n) => {
                let written = n.to_string();
                return written.strip_suffix(".0").unwrap_or(&written).into();
            }
            Value::Null
            | Value::Bool(_)
            | Value::String(_)
            | Value::Array(_)
            | Value::Object(_) => return value.to_string(),
        };
        match (indent, &deeper) {
            (Some(indent), Some(deeper)) => {
                let newline = self.newline;
                let items = items.join(&format!(",{newline}{deeper}"));
                format!("{open}{newline}{deeper}{items}{newline}{indent}{close}")
            }
            _ => {
                let pad = pad.as_deref().unwrap_or_default();
                let items = items.join(&format!(",{}", style.between()));
                format!("{open}{pad}{items}{pad}{close}")
            }
        }
    }

    /// The text with the edits made.
    fn finish(mut self) -> Result<String, SpliceError> {
        // An edit that inserts where another one ends comes after it.
        self.edits
            .sort_by_key(|(range, _)| (range.start, range.end));
        let mut result = String::with_capacity(self.text.len());
        let mut at = 0;
        for (range, written) in &self.edits {
            let kept = self.text.get(at..range.start);
            result += kept.ok_or(SpliceError::NotAsExpected)?;
            result += written;
            at = range.end;
        }
        result += &self.text[at..];
        Ok(result)
    }
}
