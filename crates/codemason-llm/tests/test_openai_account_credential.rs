//! Tests for the OpenAI account credential document and its resolution
//! precedence (spec `codexauth` FR-005, FR-006, FR-007, FR-014).
//!
//! `std::env::set_var` / `remove_var` are `unsafe` in Rust 2024; the one test
//! that sets `CODEX_HOME` restores it through a drop guard while holding the
//! crate-wide env lock (see `tests/all.rs`). Every other test injects its file
//! path directly and leaves the process environment untouched.

#![allow(unsafe_code)]

use std::ffi::OsString;
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use codemason_llm::provider::openai_account::{
    OPENAI_ACCOUNT_DISPLAY_NAME, OPENAI_ACCOUNT_PROVIDER_ID, OpenAiAccountCredential,
    OpenAiAccountTokenResponse, codex_cli_auth_path, not_configured_error,
    read_codex_cli_credential, resolve_credential, resolve_credential_from_sources,
};
use codemason_storage::Storage;
use serde_json::{Value, json};

const NOW: i64 = 1_700_000_000;

/// Encode a JWT-shaped token whose payload is `claims`.
fn jwt_with_claims(claims: Value) -> String {
    let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","typ":"JWT"}"#);
    let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).expect("encode claims"));
    format!("{header}.{payload}.signature")
}

/// An id token naming `account_id` in the `https://api.openai.com/auth` claim.
fn id_token_with_account(account_id: &str) -> String {
    jwt_with_claims(json!({
        "https://api.openai.com/auth": { "chatgpt_account_id": account_id },
        "sub": "user-1"
    }))
}

fn credential(
    access_token: &str,
    refresh_token: &str,
    id_token: &str,
    account_id: &str,
    expires_at: i64,
) -> OpenAiAccountCredential {
    OpenAiAccountCredential {
        access_token: access_token.to_string(),
        refresh_token: refresh_token.to_string(),
        id_token: id_token.to_string(),
        account_id: account_id.to_string(),
        expires_at,
    }
}

fn write_codex_file(path: &Path, value: Value) {
    let document = serde_json::to_string(&value).expect("serialize codex auth file");
    std::fs::write(path, document).expect("write codex auth file");
}

/// Restores `CODEX_HOME` when the test ends, including on panic.
struct CodexHomeGuard(Option<OsString>);

impl CodexHomeGuard {
    fn capture() -> Self {
        Self(std::env::var_os("CODEX_HOME"))
    }
}

impl Drop for CodexHomeGuard {
    fn drop(&mut self) {
        match self.0.take() {
            // SAFETY: the test holds the crate-wide env lock for its whole body.
            Some(value) => unsafe { std::env::set_var("CODEX_HOME", value) },
            // SAFETY: the test holds the crate-wide env lock for its whole body.
            None => unsafe { std::env::remove_var("CODEX_HOME") },
        }
    }
}

#[test]
fn test_openai_account_credential_document_shape_and_store_round_trip() {
    let id_token = id_token_with_account("acct_from_id_token");
    let response = OpenAiAccountTokenResponse {
        access_token: "access-token-value".to_string(),
        refresh_token: "refresh-token-value".to_string(),
        id_token: id_token.clone(),
        account_id: None,
        expires_in: 3600,
    };
    let built = OpenAiAccountCredential::from_token_response(&response, NOW)
        .expect("a token response builds a credential");
    assert_eq!(built.access_token, "access-token-value");
    assert_eq!(built.refresh_token, "refresh-token-value");
    assert_eq!(built.id_token, id_token);
    assert_eq!(built.account_id, "acct_from_id_token");
    assert_eq!(built.expires_at, NOW + 3600);

    let document = built.to_json().expect("serialize credential");
    let value: Value = serde_json::from_str(&document).expect("credential document is JSON");
    let object = value.as_object().expect("credential is a JSON object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "access_token",
            "account_id",
            "expires_at",
            "id_token",
            "refresh_token"
        ],
        "FR-005: the stored document holds exactly the five credential fields"
    );
    assert_eq!(value["access_token"], "access-token-value");
    assert_eq!(value["refresh_token"], "refresh-token-value");
    assert_eq!(value["id_token"], id_token);
    assert_eq!(value["account_id"], "acct_from_id_token");
    assert_eq!(value["expires_at"], NOW + 3600);

    // Round trip through the encrypted provider_auth store.
    let storage = Storage::open_in_memory().expect("in-memory storage");
    storage
        .set_provider_auth(OPENAI_ACCOUNT_PROVIDER_ID, &document)
        .expect("store credential document");
    let stored = storage
        .get_provider_auth(OPENAI_ACCOUNT_PROVIDER_ID)
        .expect("read stored credential")
        .expect("credential is present");
    let parsed = OpenAiAccountCredential::from_json(&stored).expect("parse stored credential");
    assert_eq!(
        parsed, built,
        "store/parse round trip preserves the credential document"
    );
}

#[test]
fn test_openai_account_credential_account_id_prefers_response_then_id_token_claim() {
    let response = OpenAiAccountTokenResponse {
        access_token: "access".to_string(),
        refresh_token: "refresh".to_string(),
        id_token: id_token_with_account("acct_claim"),
        account_id: Some("acct_response".to_string()),
        expires_in: 60,
    };
    let built = OpenAiAccountCredential::from_token_response(&response, NOW).expect("built");
    assert_eq!(
        built.account_id, "acct_response",
        "the token response's own account id wins"
    );

    let fallback = OpenAiAccountTokenResponse {
        account_id: None,
        ..response.clone()
    };
    let built = OpenAiAccountCredential::from_token_response(&fallback, NOW).expect("built");
    assert_eq!(
        built.account_id, "acct_claim",
        "FR-006: otherwise the id_token claim supplies account_id"
    );

    // With neither source naming an account id, fail without echoing tokens.
    let missing = OpenAiAccountTokenResponse {
        access_token: "secret-access-value".to_string(),
        refresh_token: "secret-refresh-value".to_string(),
        id_token: "not-a-jwt".to_string(),
        account_id: None,
        expires_in: 60,
    };
    let err = OpenAiAccountCredential::from_token_response(&missing, NOW)
        .expect_err("no account id must be refused");
    let text = format!("{err:#}");
    assert!(text.contains("account id"), "error names the gap: {text}");
    assert!(
        !text.contains("secret-access-value") && !text.contains("secret-refresh-value"),
        "error must not echo token material: {text}"
    );

    let empty_access = OpenAiAccountTokenResponse {
        access_token: "  ".to_string(),
        ..response
    };
    assert!(
        OpenAiAccountCredential::from_token_response(&empty_access, NOW).is_err(),
        "a response with no access token must be refused"
    );
}

#[test]
fn test_openai_account_credential_expiry_window() {
    let at_margin = credential("a", "r", "", "acct", NOW + 60);
    assert!(
        at_margin.expires_within(NOW, 60),
        "expiring exactly at the margin counts as within"
    );
    assert!(
        !at_margin.expires_within(NOW, 59),
        "one second past the margin is not within"
    );
    assert!(at_margin.expires_within(NOW + 60, 0));
    assert!(at_margin.expires_within(NOW + 61, 0));

    let expired = credential("a", "r", "", "acct", NOW - 1);
    assert!(expired.expires_within(NOW, 60));

    let far = credential("a", "r", "", "acct", NOW + 3600);
    assert!(!far.expires_within(NOW, 60));
}

#[test]
fn test_openai_account_credential_debug_redacts_tokens() {
    let secret_access = "access-token-SECRET";
    let secret_refresh = "refresh-token-SECRET";
    let secret_id = "id-token-SECRET";
    let cred = credential(secret_access, secret_refresh, secret_id, "acct-1", NOW);
    let rendered = format!("{cred:?}");
    for secret in [secret_access, secret_refresh, secret_id] {
        assert!(
            !rendered.contains(secret),
            "FR-019: credential Debug leaked {secret}: {rendered}"
        );
    }
    assert!(
        rendered.contains("access_token_present: true"),
        "{rendered}"
    );
    assert!(
        rendered.contains("refresh_token_present: true"),
        "{rendered}"
    );
    assert!(rendered.contains("id_token_present: true"), "{rendered}");

    let response = OpenAiAccountTokenResponse {
        access_token: secret_access.to_string(),
        refresh_token: secret_refresh.to_string(),
        id_token: secret_id.to_string(),
        account_id: Some("acct-1".to_string()),
        expires_in: 3600,
    };
    let rendered = format!("{response:?}");
    for secret in [secret_access, secret_refresh, secret_id] {
        assert!(
            !rendered.contains(secret),
            "FR-019: token response Debug leaked {secret}: {rendered}"
        );
    }
}

#[test]
fn test_resolution_prefers_the_stored_document_then_the_codex_cli_file() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let codex_path = dir.path().join("auth.json");
    let codex_access = jwt_with_claims(json!({ "exp": NOW + 600 }));
    write_codex_file(
        &codex_path,
        json!({
            "auth_mode": "chatgpt",
            "tokens": {
                "access_token": codex_access,
                "refresh_token": "codex-refresh",
                "id_token": id_token_with_account("codex-acct")
            }
        }),
    );

    let stored = credential(
        "stored-access",
        "stored-refresh",
        &id_token_with_account("stored-id-acct"),
        "stored-acct",
        NOW + 1200,
    );
    let stored_document = stored.to_json().expect("serialize stored credential");

    // FR-007: the stored document wins and is returned whole.
    let resolved = resolve_credential_from_sources(Some(&stored_document), Some(&codex_path))
        .expect("the stored document resolves");
    assert_eq!(resolved, stored);

    // A blank stored value is not a credential: fall through to the Codex file.
    for absent in [None, Some(""), Some("   ")] {
        let resolved = resolve_credential_from_sources(absent, Some(&codex_path))
            .expect("the Codex CLI file resolves");
        assert_eq!(resolved.access_token, codex_access);
        assert_eq!(resolved.refresh_token, "codex-refresh");
        assert_eq!(
            resolved.account_id, "codex-acct",
            "FR-006: account id derived from the id_token claim when tokens has none"
        );
        assert_eq!(
            resolved.expires_at,
            NOW + 600,
            "expires_at comes from the access token's exp claim"
        );
    }

    // A corrupt stored document is an error, not a silent fallback to Codex.
    let err = resolve_credential_from_sources(Some("{not json"), Some(&codex_path))
        .expect_err("a corrupt stored document must be reported");
    let text = format!("{err:#}");
    assert!(
        text.contains("openai_account"),
        "error names the provider: {text}"
    );
    assert!(
        !text.contains("codex-refresh"),
        "error must not leak another source's token: {text}"
    );
}

#[test]
fn test_codex_cli_credential_uses_tokens_account_id_and_falls_back_to_id_token() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let path = dir.path().join("auth.json");
    let access = jwt_with_claims(json!({ "exp": NOW + 900 }));
    write_codex_file(
        &path,
        json!({
            "auth_mode": "chatgpt",
            "tokens": {
                "access_token": access,
                "refresh_token": "refresh-1",
                "id_token": id_token_with_account("claim-acct"),
                "account_id": "token-acct"
            }
        }),
    );
    let cred = read_codex_cli_credential(&path)
        .expect("read")
        .expect("importable");
    assert_eq!(cred.account_id, "token-acct");
    assert_eq!(cred.expires_at, NOW + 900);

    write_codex_file(
        &path,
        json!({
            "auth_mode": "chatgpt",
            "tokens": {
                "access_token": access,
                "refresh_token": "refresh-1",
                "id_token": id_token_with_account("claim-acct")
            }
        }),
    );
    let cred = read_codex_cli_credential(&path)
        .expect("read")
        .expect("importable");
    assert_eq!(cred.account_id, "claim-acct");

    // An opaque access token has no readable expiry: expires_at is 0 so the
    // refresh path treats it as due for refresh instead of trusting it forever.
    write_codex_file(
        &path,
        json!({
            "auth_mode": "chatgpt",
            "tokens": {
                "access_token": "opaque-access-token",
                "refresh_token": "refresh-1",
                "id_token": id_token_with_account("claim-acct")
            }
        }),
    );
    let cred = read_codex_cli_credential(&path)
        .expect("read")
        .expect("importable");
    assert_eq!(cred.expires_at, 0);
}

#[test]
fn test_resolution_reports_not_configured_with_provider_guidance() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let missing = dir.path().join("missing-auth.json");
    for (codex_path, label) in [(Some(missing.as_path()), "missing file"), (None, "no path")] {
        let err = resolve_credential_from_sources(None, codex_path)
            .expect_err("no credential source must fail");
        let text = format!("{err:#}");
        assert!(
            text.contains("/provider"),
            "FR-014 ({label}): error names /provider: {text}"
        );
        assert!(
            text.contains(OPENAI_ACCOUNT_PROVIDER_ID),
            "error names the provider id: {text}"
        );
        assert!(
            text.contains(OPENAI_ACCOUNT_DISPLAY_NAME),
            "error names the display name: {text}"
        );
    }

    // A Codex file in API-key mode is not an importable ChatGPT sign-in.
    let api_key_mode = dir.path().join("api-key-auth.json");
    write_codex_file(
        &api_key_mode,
        json!({
            "auth_mode": "apikey",
            "tokens": {
                "access_token": "x",
                "refresh_token": "y",
                "id_token": "",
                "account_id": "acct"
            }
        }),
    );
    assert!(
        read_codex_cli_credential(&api_key_mode)
            .expect("read")
            .is_none()
    );
    let err = resolve_credential_from_sources(None, Some(&api_key_mode))
        .expect_err("non-chatgpt auth_mode is not importable");
    assert!(format!("{err:#}").contains("/provider"));

    let err = not_configured_error();
    let text = format!("{err:#}");
    assert!(text.contains("/provider") && text.contains(OPENAI_ACCOUNT_PROVIDER_ID));
}

#[test]
fn test_resolve_credential_reads_codex_home_auth_json() {
    let _guard = crate::global_env_lock();
    let _restore = CodexHomeGuard::capture();
    let dir = crate::test_temp_dir().expect("temp dir");
    write_codex_file(
        &dir.path().join("auth.json"),
        json!({
            "auth_mode": "chatgpt",
            "tokens": {
                "access_token": jwt_with_claims(json!({ "exp": NOW + 300 })),
                "refresh_token": "env-refresh",
                "id_token": id_token_with_account("env-acct")
            }
        }),
    );

    // SAFETY: CODEX_HOME is mutated only while the crate-wide env lock is held
    // and is restored by CodexHomeGuard on drop.
    unsafe { std::env::set_var("CODEX_HOME", dir.path()) };

    let path = codex_cli_auth_path().expect("CODEX_HOME names the auth file");
    assert_eq!(path, dir.path().join("auth.json"));
    let resolved = resolve_credential(None).expect("resolves from $CODEX_HOME/auth.json");
    assert_eq!(resolved.account_id, "env-acct");
    assert_eq!(resolved.refresh_token, "env-refresh");
}
