//! Redaction tests for the OpenAI account device-flow event pair (spec
//! `codexauth` FR-018, FR-019).
//!
//! Both events carry credential material in-process (the user code and device
//! authorization id for the start result; the complete credential document for
//! the completion event). Their `Debug` rendering must report presence only,
//! so a `tracing::debug!("{event:?}")`, an `.expect()` message or a panic
//! payload cannot leak a secret.

use codemason_types::event::Event;

#[test]
fn test_openai_device_flow_start_debug_redacts_user_code_and_device_auth_id() {
    let user_code_secret = "ABCD-1234-SECRET";
    let device_auth_secret = "device-auth-id-SECRET";
    let event = Event::OpenAiDeviceFlowStartResult {
        flow_id: 1,
        user_code: Some(user_code_secret.to_string()),
        verification_uri: Some("https://auth.openai.com/codex/device".to_string()),
        device_auth_id: Some(device_auth_secret.to_string()),
        interval: Some(5),
        expires_in: Some(900),
        error: None,
    };
    let rendered = format!("{event:?}");
    assert!(
        !rendered.contains(user_code_secret),
        "user code leaked through Debug: {rendered}"
    );
    assert!(
        !rendered.contains(device_auth_secret),
        "device authorization id leaked through Debug: {rendered}"
    );
    assert!(
        rendered.contains("user_code_present: true"),
        "Debug should report user-code presence: {rendered}"
    );
    assert!(
        rendered.contains("device_auth_id_present: true"),
        "Debug should report device-id presence: {rendered}"
    );
    assert!(
        rendered.contains("https://auth.openai.com/codex/device"),
        "the public approval URL stays readable: {rendered}"
    );
    assert!(
        rendered.contains("OpenAiDeviceFlowStartResult"),
        "{rendered}"
    );
}

#[test]
fn test_openai_device_flow_start_debug_reports_absent_fields_on_failure() {
    let event = Event::OpenAiDeviceFlowStartResult {
        flow_id: 1,
        user_code: None,
        verification_uri: None,
        device_auth_id: None,
        interval: None,
        expires_in: None,
        error: Some("the device authorization start failed".to_string()),
    };
    let rendered = format!("{event:?}");
    assert!(rendered.contains("user_code_present: false"), "{rendered}");
    assert!(
        rendered.contains("device_auth_id_present: false"),
        "{rendered}"
    );
    assert!(
        rendered.contains("the device authorization start failed"),
        "the failure message stays readable: {rendered}"
    );
}

#[test]
fn test_openai_device_flow_complete_debug_redacts_the_credential_document() {
    let access_secret = "access-token-SECRET";
    let refresh_secret = "refresh-token-SECRET";
    let id_secret = "id-token-SECRET";
    let document = format!(
        r#"{{"access_token":"{access_secret}","refresh_token":"{refresh_secret}","id_token":"{id_secret}","account_id":"acct-1","expires_at":1700000000}}"#
    );
    let event = Event::OpenAiDeviceFlowComplete {
        flow_id: 1,
        credential: Some(document),
        error: None,
    };
    let rendered = format!("{event:?}");
    for secret in [access_secret, refresh_secret, id_secret] {
        assert!(
            !rendered.contains(secret),
            "credential material leaked through Debug: {rendered}"
        );
    }
    assert!(
        rendered.contains("credential_present: true"),
        "Debug should report credential presence: {rendered}"
    );
    assert!(rendered.contains("OpenAiDeviceFlowComplete"), "{rendered}");
}

#[test]
fn test_openai_device_flow_complete_debug_keeps_only_the_error_on_failure() {
    let event = Event::OpenAiDeviceFlowComplete {
        flow_id: 1,
        credential: None,
        error: Some("OpenAI account sign-in was denied.".to_string()),
    };
    let rendered = format!("{event:?}");
    assert!(rendered.contains("credential_present: false"), "{rendered}");
    assert!(
        rendered.contains("OpenAI account sign-in was denied."),
        "{rendered}"
    );
}
