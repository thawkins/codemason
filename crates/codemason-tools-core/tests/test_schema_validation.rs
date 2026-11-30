//! External tests for `schema::validate_required_args`.
//!
//! Relocated from the inline `#[cfg(test)]` module in
//! `crates/codemason-tools-core/src/schema.rs` per the workspace test-organization
//! rule (all tests live under `tests/`).

use codemason_tools_core::schema::validate_required_args;
use serde_json::json;

#[test]
fn test_schema_no_required_fields_passes() {
    let schema = json!({"type": "object", "properties": {"a": {"type": "string"}}});
    assert!(validate_required_args(&schema, &json!({})).is_ok());
    assert!(validate_required_args(&schema, &json!({ "a": "x" })).is_ok());
    assert!(validate_required_args(&schema, &json!([1])).is_ok());
}

#[test]
fn test_schema_missing_required_field_is_rejected() {
    let schema = json!({"type": "object", "required": ["path"]});
    let err = validate_required_args(&schema, &json!({})).unwrap_err();
    assert!(err.contains("missing required parameter 'path'"), "{err}");
}

#[test]
fn test_schema_missing_required_field_names_the_key_the_call_supplied() {
    // The recorded production failure: `read` declares `path`, the model sent
    // `file_path` (the parameter `Edit`/`multi_edit` advertise). The refusal
    // must name the key that was sent, so the retry is a rename rather than a
    // guess.
    let schema = json!({
        "type": "object",
        "required": ["path"],
        "properties": {"path": {"type": "string"}, "start_line": {"type": "integer"}}
    });
    let err = validate_required_args(&schema, &json!({"file_path": "a.rs", "start_line": 10}))
        .unwrap_err();
    assert!(err.contains("missing required parameter 'path'"), "{err}");
    assert!(
        err.contains("supplied 'file_path'"),
        "the refusal must name the key the call sent: {err}"
    );
    assert!(
        err.contains("pass that value as 'path'"),
        "the refusal must state the correction: {err}"
    );
}

#[test]
fn test_schema_no_hint_when_no_supplied_key_resembles_the_parameter() {
    let schema = json!({
        "type": "object",
        "required": ["path"],
        "properties": {"path": {"type": "string"}, "num_lines": {"type": "integer"}}
    });
    let err = validate_required_args(&schema, &json!({"num_lines": 5})).unwrap_err();
    assert!(err.contains("missing required parameter 'path'"), "{err}");
    assert!(
        !err.contains("supplied"),
        "an unrelated key must not be offered as the correction: {err}"
    );
}

#[test]
fn test_schema_no_hint_for_a_declared_legacy_alias() {
    // `Edit` declares both `file_path` and the legacy `path`, so a call that
    // sent only `path` is a declared property, not a near miss - suggesting it
    // would tell the model to pass `path` as `file_path` when it already did.
    let schema = json!({
        "type": "object",
        "required": ["file_path"],
        "properties": {
            "file_path": {"type": "string"},
            "path": {"type": "string"}
        }
    });
    let err = validate_required_args(&schema, &json!({"path": "a.rs"})).unwrap_err();
    assert!(
        err.contains("missing required parameter 'file_path'"),
        "{err}"
    );
    assert!(
        !err.contains("supplied"),
        "a declared property is not a near miss: {err}"
    );
}

#[test]
fn test_schema_type_mismatch_reports_no_supplied_key() {
    let schema = json!({
        "type": "object",
        "required": ["path"],
        "properties": {"path": {"type": "string"}}
    });
    let err = validate_required_args(&schema, &json!({"path": 7})).unwrap_err();
    assert!(err.contains("'path' must be of type 'string'"), "{err}");
    assert!(!err.contains("supplied"), "{err}");
}

#[test]
fn test_schema_non_object_input_is_rejected() {
    let schema = json!({"type": "object", "required": ["path"]});
    let err = validate_required_args(&schema, &json!([1])).unwrap_err();
    assert!(err.contains("must be a JSON object, got array"), "{err}");
    let err = validate_required_args(&schema, &json!("hello")).unwrap_err();
    assert!(err.contains("got string"), "{err}");
}

#[test]
fn test_schema_type_mismatch_is_rejected() {
    let schema = json!({
        "type": "object",
        "required": ["path", "limit"],
        "properties": {
            "path": {"type": "string"},
            "limit": {"type": "integer"}
        }
    });
    let err = validate_required_args(&schema, &json!({"path": 5, "limit": 3})).unwrap_err();
    assert!(err.contains("'path' must be of type 'string'"), "{err}");
    let err = validate_required_args(&schema, &json!({"path": "a", "limit": "x"})).unwrap_err();
    assert!(err.contains("'limit' must be of type 'integer'"), "{err}");
}

#[test]
fn test_schema_valid_args_pass() {
    let schema = json!({
        "type": "object",
        "required": ["path"],
        "properties": {"path": {"type": "string"}}
    });
    assert!(validate_required_args(&schema, &json!({"path": "a"})).is_ok());
    // Unknown fields are tolerated.
    assert!(validate_required_args(&schema, &json!({"path": "a", "extra": 1})).is_ok());
}

#[test]
fn test_schema_unknown_type_declaration_passes() {
    let schema = json!({
        "type": "object",
        "required": ["value"],
        "properties": {"value": {"anyOf": [{"type": "string"}, {"type": "null"}]}}
    });
    assert!(validate_required_args(&schema, &json!({"value": "x"})).is_ok());
}

#[test]
fn test_schema_missing_properties_map_checks_presence_only() {
    let schema = json!({"type": "object", "required": ["a"]});
    assert!(validate_required_args(&schema, &json!({"a": 1})).is_ok());
}

// -- Deprecated aliases (`deprecatedAliases` on a declared property) ----------

/// A schema that declares `file_path` as a deprecated alias of `path`, the shape
/// the `read` tool publishes.
fn read_like_schema() -> serde_json::Value {
    json!({
        "type": "object",
        "required": ["path"],
        "properties": {
            "path": {
                "type": "string",
                "deprecatedAliases": ["file_path"]
            },
            "num_lines": {"type": "integer"}
        }
    })
}

#[test]
fn test_schema_a_declared_alias_satisfies_the_required_parameter() {
    // `validate_required_args` runs before the tool body, so an alias the
    // validator did not honour would refuse the call before `read` could accept
    // it. Accepting the alias here is what makes the compatibility spelling work
    // at all.
    assert!(
        validate_required_args(
            &read_like_schema(),
            &json!({"file_path": "a.rs", "num_lines": 5})
        )
        .is_ok()
    );
    // The canonical spelling still passes, and so does both together.
    assert!(validate_required_args(&read_like_schema(), &json!({"path": "a.rs"})).is_ok());
    assert!(
        validate_required_args(
            &read_like_schema(),
            &json!({"path": "a.rs", "file_path": "b.rs"})
        )
        .is_ok()
    );
}

#[test]
fn test_schema_a_declared_alias_is_still_type_checked() {
    // The alias is a spelling of the same parameter, so its value must satisfy
    // the canonical property's type; the message names the key the call sent.
    let err = validate_required_args(&read_like_schema(), &json!({"file_path": 7})).unwrap_err();
    assert!(
        err.contains("'file_path' must be of type 'string'"),
        "{err}"
    );
}

#[test]
fn test_schema_a_property_with_no_alias_still_refuses_the_missing_key() {
    // `write` declares `path` with no `deprecatedAliases`, so `file_path` there
    // remains a missing-argument refusal carrying the near-miss hint.
    let schema = json!({
        "type": "object",
        "required": ["path"],
        "properties": {"path": {"type": "string"}}
    });
    let err = validate_required_args(&schema, &json!({"file_path": "a.rs"})).unwrap_err();
    assert!(err.contains("missing required parameter 'path'"), "{err}");
    assert!(err.contains("supplied 'file_path'"), "{err}");
}

#[test]
fn test_schema_an_alias_does_not_excuse_an_unrelated_required_parameter() {
    // Honouring an alias must not turn the validator into a check that accepts
    // anything: a second required parameter still fails when it is absent.
    let schema = json!({
        "type": "object",
        "required": ["path", "content"],
        "properties": {
            "path": {"type": "string", "deprecatedAliases": ["file_path"]},
            "content": {"type": "string"}
        }
    });
    let err = validate_required_args(&schema, &json!({"file_path": "a.rs"})).unwrap_err();
    assert!(err.contains("'content'"), "{err}");
}
