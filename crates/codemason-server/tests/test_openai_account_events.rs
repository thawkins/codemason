//! SSE mapping and redaction tests for the OpenAI account device-flow event
//! pair (spec `codexauth` FR-018, FR-019).
//!
//! The SSE stream must carry the event names and only presence flags for the
//! user code, device authorization id and credential document; log rendering
//! must agree.

use codemason_agent::event::Event;
use codemason_server::sse::{event_to_parts, redacted_event_debug};
use serde_json::Value;

fn parts(event: &Event) -> (&'static str, Value) {
    let (name, json) = event_to_parts(event);
    let value: Value = serde_json::from_str(&json).expect("payload must be valid JSON");
    (name, value)
}

#[test]
fn test_openai_device_flow_start_sse_name_and_payload_hide_secrets() {
    let (name, value) = parts(&Event::OpenAiDeviceFlowStartResult {
        flow_id: 1,
        user_code: Some("ABCD-1234-SECRET".into()),
        verification_uri: Some("https://auth.openai.com/codex/device".into()),
        device_auth_id: Some("device-auth-secret".into()),
        interval: Some(5),
        expires_in: Some(900),
        error: None,
    });
    assert_eq!(name, "openai_device_flow_start_result");
    assert_eq!(value["user_code_present"], true);
    assert_eq!(value["device_auth_id_present"], true);
    assert_eq!(
        value["verification_uri"],
        "https://auth.openai.com/codex/device"
    );
    assert_eq!(value["interval"], 5);
    assert_eq!(value["expires_in"], 900);
    assert!(value["error"].is_null());
    let rendered = value.to_string();
    assert!(
        !rendered.contains("ABCD-1234-SECRET"),
        "user code leaked in SSE payload: {rendered}"
    );
    assert!(
        !rendered.contains("device-auth-secret"),
        "device id leaked in SSE payload: {rendered}"
    );
    assert!(value.get("user_code").is_none());
    assert!(value.get("device_auth_id").is_none());
}

#[test]
fn test_openai_device_flow_start_sse_reports_absent_fields_on_failure() {
    let (name, value) = parts(&Event::OpenAiDeviceFlowStartResult {
        flow_id: 1,
        user_code: None,
        verification_uri: None,
        device_auth_id: None,
        interval: None,
        expires_in: None,
        error: Some("device authorization start failed".into()),
    });
    assert_eq!(name, "openai_device_flow_start_result");
    assert_eq!(value["user_code_present"], false);
    assert_eq!(value["device_auth_id_present"], false);
    assert_eq!(value["error"], "device authorization start failed");
}

#[test]
fn test_openai_device_flow_complete_sse_name_and_payload_hide_credential() {
    let document = r#"{"access_token":"access-secret","refresh_token":"refresh-secret","id_token":"id-secret","account_id":"acct-1","expires_at":1700000000}"#;
    let event = Event::OpenAiDeviceFlowComplete {
        flow_id: 1,
        credential: Some(document.to_string()),
        error: None,
    };
    let (name, value) = parts(&event);
    assert_eq!(name, "openai_device_flow_complete");
    assert_eq!(value["credential_present"], true);
    assert!(value["error"].is_null());
    let rendered = value.to_string();
    assert!(
        !rendered.contains("access-secret")
            && !rendered.contains("refresh-secret")
            && !rendered.contains("id-secret"),
        "credential material leaked in SSE payload: {rendered}"
    );
    assert!(value.get("credential").is_none());

    let debug = redacted_event_debug(&event);
    assert!(!debug.contains("access-secret"), "{debug}");
    assert!(!debug.contains("refresh-secret"), "{debug}");
    assert!(!debug.contains("id-secret"), "{debug}");
    assert!(debug.contains("credential_present: true"), "{debug}");
}

#[test]
fn test_openai_device_flow_complete_sse_failure_carries_no_credential() {
    let (name, value) = parts(&Event::OpenAiDeviceFlowComplete {
        flow_id: 1,
        credential: None,
        error: Some("OpenAI account sign-in code expired".into()),
    });
    assert_eq!(name, "openai_device_flow_complete");
    assert_eq!(value["credential_present"], false);
    assert_eq!(value["error"], "OpenAI account sign-in code expired");
}

#[test]
fn test_openai_device_flow_redacted_debug_hides_both_secret_fields() {
    let start = Event::OpenAiDeviceFlowStartResult {
        flow_id: 1,
        user_code: Some("ABCD-1234-SECRET".into()),
        verification_uri: Some("https://auth.openai.com/codex/device".into()),
        device_auth_id: Some("device-auth-secret".into()),
        interval: Some(5),
        expires_in: Some(900),
        error: None,
    };
    let rendered = redacted_event_debug(&start);
    assert!(!rendered.contains("ABCD-1234-SECRET"), "{rendered}");
    assert!(!rendered.contains("device-auth-secret"), "{rendered}");
    assert!(rendered.contains("user_code_present: true"), "{rendered}");
    assert!(
        rendered.contains("device_auth_id_present: true"),
        "{rendered}"
    );
}
