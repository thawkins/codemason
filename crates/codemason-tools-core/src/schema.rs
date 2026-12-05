//! Minimal argument validation against a tool's declared JSON schema.
//!
//! Every [`Tool`](crate::Tool) publishes a JSON-Schema-shaped
//! `parameters_schema()` that is used to describe the tool to the model, but
//! nothing previously enforced it at dispatch time: any parsed arguments value
//! was handed to the tool implementation unchecked. This module provides the
//! central, deliberately conservative validator used by the session processor.
//!
//! Only two things are enforced, because both are universally safe:
//!
//! 1. every field listed in the schema's `required` array is present, and
//! 2. when a required property declares a primitive `type`, the argument's
//!    JSON type matches it.
//!
//! Unknown/extra fields, optional fields, enums, patterns, and compound types
//! (`anyOf` and friends) are intentionally not enforced - tool implementations
//! remain free to accept or reject them with their own, more precise errors.

use serde_json::Value;

/// Validates `input` against the required parameters declared in `schema`.
///
/// # Errors
///
/// Returns a machine-corrective message naming the offending parameter when a
/// required field is missing, a required field's type mismatches its declared
/// primitive `type`, or `input` is not a JSON object while the schema declares
/// required fields.
pub fn validate_required_args(schema: &Value, input: &Value) -> Result<(), String> {
    let Some(required) = schema.get("required").and_then(Value::as_array) else {
        return Ok(());
    };
    if required.is_empty() {
        return Ok(());
    }
    let properties = schema.get("properties").and_then(Value::as_object);
    let Some(object) = input.as_object() else {
        return Err(format!(
            "arguments must be a JSON object, got {}",
            json_type_name(input)
        ));
    };
    for required_field in required {
        let Some(field_name) = required_field.as_str() else {
            continue;
        };
        let declared_type = properties
            .and_then(|props| props.get(field_name))
            .and_then(|prop| prop.get("type"))
            .and_then(Value::as_str);
        // A property that declares a deprecated alias (`read`'s `file_path` for
        // `path`) is satisfied either by its own spelling or by the alias, so
        // the required check - and the type check below - measure whichever the
        // call actually supplied.
        let present_key = object
            .contains_key(field_name)
            .then(|| field_name.to_string())
            .or_else(|| deprecated_alias_for(properties, field_name));
        let Some(field_value) = present_key.as_deref().and_then(|k| object.get(k)) else {
            // FR-009 (spec `uniformtools`) requires the corrective result to
            // name the offending parameter *and its declared type*, so the
            // message states the type here rather than leaving the caller to
            // look it up a second time from the same schema.
            let base = match declared_type {
                Some(expected_type) => format!(
                    "missing required parameter '{field_name}', which is declared as type \
                     '{expected_type}'"
                ),
                None => format!("missing required parameter '{field_name}'"),
            };
            // A model that reuses a sibling tool's spelling (`file_path` on
            // `read`, which declares `path`) otherwise gets a refusal naming a
            // parameter it never sent, and has to guess on the retry. Naming the
            // supplied key turns the refusal into the one correction it needs.
            return Err(match near_miss_key(object, properties, field_name) {
                Some(supplied) => format!(
                    "{base}; the call supplied '{supplied}' instead - pass that value as \
                     '{field_name}'"
                ),
                None => base,
            });
        };
        let Some(expected_type) = declared_type else {
            continue;
        };
        if !declared_type_matches(expected_type, field_value) {
            // Name the spelling the call actually used, so a value sent under
            // `file_path` is not reported against a `path` key it never had.
            let used = present_key.as_deref().unwrap_or(field_name);
            return Err(format!(
                "parameter '{used}' must be of type '{expected_type}', got {}",
                json_type_name(field_value)
            ));
        }
    }
    Ok(())
}

/// Returns the first non-empty deprecated alias the schema declares for
/// `field_name`, if any.
///
/// It does not look at the call: with two aliases declared, a call using the
/// second is not matched. Every schema declares at most one today
/// (`read`'s `file_path`).
///
/// A tool declares the compatibility spelling in its schema rather than as a
/// second property, so the model-facing property list keeps exactly one name
/// per parameter:
///
/// ```json
/// "path": { "type": "string", "deprecatedAliases": ["file_path"] }
/// ```
///
/// The alias is accepted for compatibility only (`read` gained `file_path`
/// because models reuse the `Edit`/`multi_edit` spelling); it is the canonical
/// spelling that the schema advertises and that the tool reads.
fn deprecated_alias_for(
    properties: Option<&serde_json::Map<String, Value>>,
    field_name: &str,
) -> Option<String> {
    properties
        .and_then(|props| props.get(field_name))
        .and_then(|prop| prop.get("deprecatedAliases"))
        .and_then(Value::as_array)?
        .iter()
        .filter_map(Value::as_str)
        .find(|alias| !alias.is_empty())
        .map(str::to_string)
}

/// Returns the argument key `input` supplied in place of the missing
/// `field_name`, if one of its keys plausibly names the same parameter.
///
/// Only a key the schema does **not** declare can be a near miss: a declared
/// property is a different parameter (the `Edit` tool declares both `file_path`
/// and legacy `path`), so suggesting it would be wrong.
///
/// Matching is deliberately narrow - the two names, compared after lowercasing
/// and dropping `_`/`-`, must be equal, one must be a suffix of the other
/// (`file_path` / `path`, `start_line` / `line`), or they must differ by at most
/// one character. Anything looser would offer a hint on an unrelated key and
/// teach the model a wrong correction.
fn near_miss_key(
    object: &serde_json::Map<String, Value>,
    properties: Option<&serde_json::Map<String, Value>>,
    field_name: &str,
) -> Option<String> {
    let target = fold_key_name(field_name);
    let mut best: Option<(usize, String)> = None;
    for key in object.keys() {
        if properties.is_some_and(|props| props.contains_key(key)) {
            continue;
        }
        let candidate = fold_key_name(key);
        let distance = if candidate == target {
            0
        } else if candidate.ends_with(&target) || target.ends_with(&candidate) {
            candidate.len().abs_diff(target.len())
        } else {
            let edit = edit_distance(&candidate, &target);
            if edit > 1 {
                continue;
            }
            edit
        };
        if best
            .as_ref()
            .is_none_or(|(best_distance, _)| distance < *best_distance)
        {
            best = Some((distance, key.clone()));
        }
    }
    best.map(|(_, key)| key)
}

/// Normalises a parameter name for near-miss comparison: lowercase, with `_`
/// and `-` removed, so `file_path`, `filePath` and `file-path` agree.
fn fold_key_name(name: &str) -> String {
    name.chars()
        .filter(|c| *c != '_' && *c != '-')
        .flat_map(char::to_lowercase)
        .collect()
}

/// Levenshtein edit distance between two strings, over characters.
fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    let mut current = vec![0usize; b.len() + 1];
    for (i, a_char) in a.iter().enumerate() {
        current[0] = i + 1;
        for (j, b_char) in b.iter().enumerate() {
            let substitution = previous[j] + usize::from(a_char != b_char);
            current[j + 1] = substitution.min(previous[j + 1] + 1).min(current[j] + 1);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[b.len()]
}

/// Returns `true` when `value`'s JSON type satisfies the schema `type` string.
///
/// Unrecognised type strings (compound declarations, vendor extensions) are
/// treated as satisfied.
fn declared_type_matches(expected: &str, value: &Value) -> bool {
    match expected {
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "number" => value.is_number(),
        // JSON has no integer type; serde_json exposes it as i64/u64.
        "integer" => value.is_i64() || value.is_u64(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        "null" => value.is_null(),
        _ => true,
    }
}

/// Returns a human-readable name for `value`'s JSON type.
fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Renames argument keys that differ from a declared property only by ASCII
/// letter case onto the declared spelling, leaving every other key untouched.
///
/// A model that capitalises a parameter (`EXPRESSION` for `expression`, `PATH`
/// for `path`) sent a value the tool can use; [`validate_required_args`], which
/// matches keys exactly, could not see it. Folding here - after the decode and
/// before the schema check - means the validator and the tool body read one
/// spelling, and a payload that never mentioned the key is still refused.
///
/// Only a *unique* case-insensitive match folds: two declared properties that
/// differ only by case must not make the choice depend on map order. A schema
/// with no declared `properties` (a parameterless tool) is returned unchanged,
/// and so is any input that is not a JSON object.
///
/// # Examples
///
/// ```
/// use codemason_tools_core::schema::fold_argument_keys;
/// use serde_json::json;
///
/// let schema = json!({"properties": {"expression": {"type": "string"}}});
/// let folded = fold_argument_keys(&schema, json!({"EXPRESSION": "6*7"}));
/// assert_eq!(folded, json!({"expression": "6*7"}));
/// ```
#[must_use]
pub fn fold_argument_keys(schema: &Value, input: Value) -> Value {
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return input;
    };
    let Value::Object(mut map) = input else {
        return input;
    };
    let folded: Vec<(String, String)> = map
        .keys()
        .filter(|key| !properties.contains_key(*key))
        .filter_map(|key| {
            let mut matches = properties
                .keys()
                .filter(|declared| declared.eq_ignore_ascii_case(key));
            let declared = matches.next()?;
            // Only a unique match is a fold: two declared properties that differ
            // only by case must not make the choice depend on map order.
            if matches.next().is_some() {
                return None;
            }
            Some((key.clone(), declared.clone()))
        })
        .collect();
    for (from, to) in folded {
        if let Some(value) = map.remove(&from) {
            map.entry(to).or_insert(value);
        }
    }
    Value::Object(map)
}
