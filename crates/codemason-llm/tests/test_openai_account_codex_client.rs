//! Offline tests for the OpenAI account Codex Responses client (spec `codexauth`
//! FR-008, FR-010, NFR-003).
//!
//! Every HTTP call is served by scripted loopback `TcpListener`s: one for the
//! Codex inference endpoint and, for the 401 tests, one for the OAuth token
//! endpoint. The 401 tests install a recording credential sink so they can
//! assert the rotated refresh token is persisted.

#![allow(clippy::await_holding_lock)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use codemason_llm::Provider;
use codemason_llm::llm::{
    ChatContent, ChatMessage, ChatRequest, LlmClient, StreamEvent, ToolDefinition,
};
use codemason_llm::provider::openai_account::{
    CodexResponsesClient, OPENAI_ACCOUNT_CLIENT_ID, OPENAI_ACCOUNT_CODEX_BASE_URL,
    OPENAI_ACCOUNT_CODEX_RESPONSES_URL, OPENAI_ACCOUNT_OPENAI_BETA, OPENAI_ACCOUNT_ORIGINATOR,
    OPENAI_ACCOUNT_PROVIDER_ID, OPENAI_ACCOUNT_REASONING_INCLUDE, OpenAiAccountCredential,
    OpenAiAccountDeviceClient, OpenAiAccountProvider,
};
use codemason_types::ThinkingConfig;
use codemason_types::event::FinishReason;
use codemason_types::provider_auth::{
    ProviderAuthSink, provider_auth_sink, set_provider_auth_sink,
};
use codemason_types::thinking::ThinkingLevel;
use futures::StreamExt;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const NOW: i64 = 1_700_000_000;

fn jwt_with_claims(claims: Value) -> String {
    let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","typ":"JWT"}"#);
    let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).expect("encode claims"));
    format!("{header}.{payload}.signature")
}

fn id_token_with_account(account_id: &str) -> String {
    jwt_with_claims(json!({
        "https://api.openai.com/auth": { "chatgpt_account_id": account_id },
        "sub": "user-1"
    }))
}

fn credential(
    access_token: &str,
    refresh_token: &str,
    account_id: &str,
    expires_at: i64,
) -> OpenAiAccountCredential {
    OpenAiAccountCredential {
        access_token: access_token.to_string(),
        refresh_token: refresh_token.to_string(),
        id_token: id_token_with_account(account_id),
        account_id: account_id.to_string(),
        expires_at,
    }
}

fn credential_json(access_token: &str, refresh_token: &str, account_id: &str) -> String {
    credential(access_token, refresh_token, account_id, NOW + 3600)
        .to_json()
        .expect("serialize credential")
}

fn make_request(model: &str) -> ChatRequest {
    ChatRequest {
        model: model.to_string(),
        messages: Arc::new(vec![ChatMessage {
            role: "user".to_string(),
            content: ChatContent::Text("Say hello.".to_string()),
        }]),
        tools: Arc::new(Vec::new()),
        temperature: None,
        top_p: None,
        max_tokens: Some(128),
        system: None,
        options: HashMap::new(),
        session_id: None,
        request_id: None,
        stream_timeout_secs: Some(5),
        thinking: None,
    }
}

fn sse_body(frames: &[Value]) -> String {
    let mut out = String::new();
    for frame in frames {
        out.push_str("data: ");
        out.push_str(&frame.to_string());
        out.push_str("\n\n");
    }
    out
}

async fn drain(
    mut stream: std::pin::Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>,
) -> Vec<StreamEvent> {
    let mut events = Vec::new();
    while let Some(event) = stream.next().await {
        events.push(event);
    }
    events
}

fn event_text(events: &[StreamEvent]) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

// -- Recording credential sink --------------------------------------------

#[derive(Default)]
struct RecordingSink {
    calls: Mutex<Vec<(String, String)>>,
}

impl RecordingSink {
    fn calls(&self) -> Vec<(String, String)> {
        self.calls.lock().expect("sink lock").clone()
    }
}

impl ProviderAuthSink for RecordingSink {
    fn set_provider_auth(&self, provider_id: &str, credential: &str) -> anyhow::Result<()> {
        self.calls
            .lock()
            .expect("sink lock")
            .push((provider_id.to_string(), credential.to_string()));
        Ok(())
    }
}

struct SinkScope {
    restore: Option<Arc<dyn ProviderAuthSink>>,
    _lock: MutexGuard<'static, ()>,
}

impl SinkScope {
    fn install(sink: Arc<dyn ProviderAuthSink>) -> Self {
        let lock = crate::global_env_lock();
        let restore = provider_auth_sink();
        set_provider_auth_sink(Some(sink));
        Self {
            restore,
            _lock: lock,
        }
    }
}

impl Drop for SinkScope {
    fn drop(&mut self) {
        set_provider_auth_sink(self.restore.take());
    }
}

fn recording_sink(sink: &Arc<RecordingSink>) -> Arc<dyn ProviderAuthSink> {
    let concrete: Arc<RecordingSink> = Arc::clone(sink);
    concrete
}

// -- Scripted loopback HTTP server ----------------------------------------

#[derive(Debug, Clone)]
struct CapturedRequest {
    method: String,
    path: String,
    headers: String,
    body: String,
}

fn header(request: &CapturedRequest, name: &str) -> Option<String> {
    request.headers.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name)
            .then(|| value.trim().to_string())
    })
}

struct MockResponse {
    status: u16,
    content_type: &'static str,
    body: String,
}

impl MockResponse {
    fn json(status: u16, body: Value) -> Self {
        Self {
            status,
            content_type: "application/json",
            body: body.to_string(),
        }
    }

    fn sse(body: String) -> Self {
        Self {
            status: 200,
            content_type: "text/event-stream",
            body,
        }
    }
}

async fn read_request(socket: &mut tokio::net::TcpStream) -> Option<CapturedRequest> {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        let n = socket.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        let Some(pos) = buf.windows(4).position(|window| window == b"\r\n\r\n") else {
            continue;
        };
        let header_end = pos + 4;
        let headers = String::from_utf8_lossy(&buf[..header_end]).into_owned();
        let content_length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                if name.eq_ignore_ascii_case("content-length") {
                    value.trim().parse::<usize>().ok()
                } else {
                    None
                }
            })
            .unwrap_or(0);
        while buf.len() < header_end + content_length {
            let n = socket.read(&mut chunk).await.ok()?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        let body_end = (header_end + content_length).min(buf.len());
        let request_line = headers.lines().next().unwrap_or_default();
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or_default().to_string();
        let path = parts.next().unwrap_or_default().to_string();
        return Some(CapturedRequest {
            method,
            path,
            headers,
            body: String::from_utf8_lossy(&buf[header_end..body_end]).into_owned(),
        });
    }
}

async fn spawn_server(responses: Vec<MockResponse>) -> (String, Arc<Mutex<Vec<CapturedRequest>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let captured = Arc::new(Mutex::new(Vec::new()));
    let captured_server = Arc::clone(&captured);
    tokio::spawn(async move {
        for response in responses {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            if let Some(request) = read_request(&mut socket).await {
                captured_server.lock().expect("capture lock").push(request);
            }
            let reply = format!(
                "HTTP/1.1 {} X\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response.status,
                response.content_type,
                response.body.len(),
                response.body
            );
            let _ = socket.write_all(reply.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    });
    (format!("http://{addr}"), captured)
}

fn captured_requests(captured: &Arc<Mutex<Vec<CapturedRequest>>>) -> Vec<CapturedRequest> {
    captured.lock().expect("capture lock").clone()
}

fn form_value(body: &str, key: &str) -> Option<String> {
    body.split('&').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        if name != key {
            return None;
        }
        let mut decoded = String::new();
        let bytes = value.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'%' if i + 2 < bytes.len() => {
                    let hex = &value[i + 1..i + 3];
                    decoded.push(u8::from_str_radix(hex, 16).ok().map(char::from)?);
                    i += 3;
                }
                b'+' => {
                    decoded.push(' ');
                    i += 1;
                }
                other => {
                    decoded.push(other as char);
                    i += 1;
                }
            }
        }
        Some(decoded)
    })
}

// -- Tests -----------------------------------------------------------------

#[test]
fn test_codex_endpoint_constants_agree() {
    assert_eq!(
        OPENAI_ACCOUNT_CODEX_BASE_URL,
        "https://chatgpt.com/backend-api/codex"
    );
    assert_eq!(
        OPENAI_ACCOUNT_CODEX_RESPONSES_URL,
        "https://chatgpt.com/backend-api/codex/responses"
    );
    assert_eq!(
        OPENAI_ACCOUNT_CODEX_RESPONSES_URL,
        format!("{OPENAI_ACCOUNT_CODEX_BASE_URL}/responses")
    );
    assert_eq!(OPENAI_ACCOUNT_OPENAI_BETA, "responses=experimental");
    assert_eq!(OPENAI_ACCOUNT_ORIGINATOR, "codex_cli_rs");
    assert_eq!(
        OPENAI_ACCOUNT_REASONING_INCLUDE,
        "reasoning.encrypted_content"
    );
}

#[tokio::test]
async fn test_codex_client_sends_required_headers_and_body() {
    let frames = sse_body(&[
        json!({"type": "response.created"}),
        json!({"type": "response.output_text.delta", "delta": "hello"}),
        json!({
            "type": "response.completed",
            "response": {"usage": {"input_tokens": 11, "output_tokens": 7}}
        }),
    ]);
    let (base, captured) = spawn_server(vec![MockResponse::sse(frames)]).await;
    let base_url = format!("{base}/backend-api/codex");
    let document = credential_json("access-secret", "refresh-secret", "acct-42");
    let provider = OpenAiAccountProvider::new();
    let client = provider
        .create_client(&document, Some(&base_url), &HashMap::new())
        .await
        .expect("provider creates a Codex client");

    let mut request = make_request("gpt-5.1-codex");
    request.tools = Arc::new(vec![ToolDefinition {
        name: "read_file".to_string(),
        description: "Read a file".to_string(),
        parameters: json!({
            "type": "object",
            "properties": {"path": {"type": "string"}},
            "required": ["path"]
        }),
    }]);
    request.thinking = Some(ThinkingConfig {
        enabled: true,
        level: ThinkingLevel::High,
        budget_tokens: None,
        display: None,
    });

    let events = drain(client.chat(request).await.expect("chat succeeds")).await;
    assert_eq!(event_text(&events), "hello");
    assert!(
        events.iter().any(|event| matches!(
            event,
            StreamEvent::Usage {
                input_tokens: 11,
                output_tokens: 7
            }
        )),
        "usage must be decoded: {events:?}"
    );
    assert!(
        events.iter().any(|event| matches!(
            event,
            StreamEvent::Finish {
                reason: FinishReason::Stop
            }
        )),
        "stream must finish: {events:?}"
    );

    let requests = captured_requests(&captured);
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/backend-api/codex/responses");
    assert_eq!(
        header(request, "authorization").as_deref(),
        Some("Bearer access-secret")
    );
    assert_eq!(
        header(request, "chatgpt-account-id").as_deref(),
        Some("acct-42")
    );
    assert_eq!(
        header(request, "openai-beta").as_deref(),
        Some(OPENAI_ACCOUNT_OPENAI_BETA)
    );
    assert_eq!(
        header(request, "originator").as_deref(),
        Some(OPENAI_ACCOUNT_ORIGINATOR)
    );

    let body: Value = serde_json::from_str(&request.body).expect("JSON body");
    assert_eq!(body["store"], false, "FR-008: store must be false");
    assert_eq!(body["stream"], true, "FR-008: stream must be true");
    assert_eq!(
        body["include"],
        json!([OPENAI_ACCOUNT_REASONING_INCLUDE]),
        "FR-008: reasoning include"
    );
    assert_eq!(body["model"], "gpt-5.1-codex");
    assert_eq!(body["reasoning"]["effort"], "high");
    assert_eq!(body["tools"][0]["type"], "function");
    assert_eq!(body["tools"][0]["name"], "read_file");
    assert!(
        body["tools"][0].get("function").is_none(),
        "the Responses tool item must be flattened: {}",
        body["tools"][0]
    );
    assert_eq!(body["input"][0]["role"], "user");
    assert_eq!(body["input"][0]["content"], "Say hello.");
}

#[tokio::test]
async fn test_codex_client_decodes_tool_call_stream_through_responses_profile() {
    let frames = sse_body(&[
        json!({
            "type": "response.output_item.added",
            "item": {"type": "function_call", "call_id": "call_1", "name": "read_file"}
        }),
        json!({
            "type": "response.function_call_arguments.delta",
            "call_id": "call_1",
            "delta": "{\"path\":"
        }),
        json!({
            "type": "response.function_call_arguments.delta",
            "call_id": "call_1",
            "delta": "\"notes.txt\"}"
        }),
        json!({"type": "response.function_call_arguments.done", "call_id": "call_1"}),
        json!({
            "type": "response.completed",
            "response": {"usage": {"input_tokens": 5, "output_tokens": 3}}
        }),
    ]);
    let (base, _captured) = spawn_server(vec![MockResponse::sse(frames)]).await;
    let client = CodexResponsesClient::new(
        credential("access", "refresh", "acct-1", NOW + 3600),
        &format!("{base}/backend-api/codex"),
    );
    let events = drain(
        client
            .chat(make_request("gpt-5.1-codex"))
            .await
            .expect("chat succeeds"),
    )
    .await;

    assert!(
        events.iter().any(|event| matches!(
            event,
            StreamEvent::ToolCallStart { id, name } if id == "call_1" && name == "read_file"
        )),
        "tool call start missing: {events:?}"
    );
    let args: String = events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::ToolCallDelta { id, args_json } if id == "call_1" => {
                Some(args_json.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(args, "{\"path\":\"notes.txt\"}");
    assert!(
        events.iter().any(|event| matches!(
            event,
            StreamEvent::ToolCallEnd { id } if id == "call_1"
        )),
        "tool call end missing: {events:?}"
    );
    assert!(
        events.iter().any(|event| matches!(
            event,
            StreamEvent::Finish {
                reason: FinishReason::Stop
            }
        )),
        "stream must finish: {events:?}"
    );
}

#[tokio::test]
async fn test_codex_client_401_refreshes_once_persists_and_retries() {
    let recorder = Arc::new(RecordingSink::default());
    let _scope = SinkScope::install(recording_sink(&recorder));

    let (inference_base, inference_captured) = spawn_server(vec![
        MockResponse::json(401, json!({"error": "unauthorized"})),
        MockResponse::sse(sse_body(&[
            json!({"type": "response.output_text.delta", "delta": "after refresh"}),
            json!({"type": "response.completed", "response": {}}),
        ])),
        MockResponse::sse(sse_body(&[
            json!({"type": "response.output_text.delta", "delta": "second call"}),
            json!({"type": "response.completed", "response": {}}),
        ])),
    ])
    .await;
    let new_id_token = id_token_with_account("acct-1");
    let (auth_base, auth_captured) = spawn_server(vec![MockResponse::json(
        200,
        json!({
            "access_token": "new-access",
            "refresh_token": "new-refresh",
            "id_token": new_id_token,
            "expires_in": 3600
        }),
    )])
    .await;
    let auth_client = OpenAiAccountDeviceClient::with_endpoints(
        format!("{auth_base}/unused"),
        format!("{auth_base}/unused"),
        format!("{auth_base}/oauth/token"),
    );
    let current = credential("old-access", "old-refresh", "acct-1", NOW + 10);
    let client = CodexResponsesClient::with_auth_client(
        current,
        &format!("{inference_base}/backend-api/codex"),
        auth_client,
    );

    let first = drain(
        client
            .chat(make_request("gpt-5.1-codex"))
            .await
            .expect("401 triggers a refresh and a retry"),
    )
    .await;
    assert_eq!(event_text(&first), "after refresh");
    let second = drain(
        client
            .chat(make_request("gpt-5.1-codex"))
            .await
            .expect("second request uses the rotated token"),
    )
    .await;
    assert_eq!(event_text(&second), "second call");

    let inference = captured_requests(&inference_captured);
    assert_eq!(inference.len(), 3, "one 401, one retry, one follow-up");
    assert_eq!(
        header(&inference[0], "authorization").as_deref(),
        Some("Bearer old-access")
    );
    assert_eq!(
        header(&inference[1], "authorization").as_deref(),
        Some("Bearer new-access")
    );
    assert_eq!(
        header(&inference[2], "authorization").as_deref(),
        Some("Bearer new-access")
    );
    for request in &inference {
        assert_eq!(
            header(request, "chatgpt-account-id").as_deref(),
            Some("acct-1")
        );
        assert_eq!(request.path, "/backend-api/codex/responses");
    }

    let auth = captured_requests(&auth_captured);
    assert_eq!(auth.len(), 1, "exactly one refresh request");
    assert_eq!(auth[0].path, "/oauth/token");
    assert_eq!(
        form_value(&auth[0].body, "grant_type").as_deref(),
        Some("refresh_token")
    );
    assert_eq!(
        form_value(&auth[0].body, "refresh_token").as_deref(),
        Some("old-refresh")
    );
    assert_eq!(
        form_value(&auth[0].body, "client_id").as_deref(),
        Some(OPENAI_ACCOUNT_CLIENT_ID)
    );

    let calls = recorder.calls();
    assert_eq!(calls.len(), 1, "the rotated credential is persisted once");
    assert_eq!(calls[0].0, OPENAI_ACCOUNT_PROVIDER_ID);
    let stored = OpenAiAccountCredential::from_json(&calls[0].1).expect("stored document parses");
    assert_eq!(stored.access_token, "new-access");
    assert_eq!(stored.refresh_token, "new-refresh");
    assert_eq!(stored.account_id, "acct-1");
}

#[tokio::test]
async fn test_codex_client_401_refresh_failure_names_provider_and_does_not_retry() {
    let recorder = Arc::new(RecordingSink::default());
    let _scope = SinkScope::install(recording_sink(&recorder));

    let (inference_base, inference_captured) = spawn_server(vec![MockResponse::json(
        401,
        json!({"error": "unauthorized"}),
    )])
    .await;
    let (auth_base, auth_captured) = spawn_server(vec![MockResponse::json(
        400,
        json!({"error": "invalid_grant"}),
    )])
    .await;
    let auth_client = OpenAiAccountDeviceClient::with_endpoints(
        format!("{auth_base}/unused"),
        format!("{auth_base}/unused"),
        format!("{auth_base}/oauth/token"),
    );
    let current = credential(
        "old-access-SECRET",
        "old-refresh-SECRET",
        "acct-1",
        NOW + 10,
    );
    let client = CodexResponsesClient::with_auth_client(
        current,
        &format!("{inference_base}/backend-api/codex"),
        auth_client,
    );

    let err = match client.chat(make_request("gpt-5.1-codex")).await {
        Ok(_) => panic!("a failed refresh must fail the request"),
        Err(err) => err,
    };
    let text = format!("{err:#}");
    assert!(text.contains("/provider"), "error names /provider: {text}");
    assert!(
        text.contains(OPENAI_ACCOUNT_PROVIDER_ID),
        "error names the provider: {text}"
    );
    assert!(
        !text.contains("old-access-SECRET") && !text.contains("old-refresh-SECRET"),
        "error must not carry credential material: {text}"
    );
    assert_eq!(
        captured_requests(&inference_captured).len(),
        1,
        "a failed refresh must not retry the inference request"
    );
    assert_eq!(captured_requests(&auth_captured).len(), 1);
    assert!(recorder.calls().is_empty(), "nothing persisted on failure");
}

#[tokio::test]
async fn test_codex_client_401_retry_still_unauthorized_names_provider_command() {
    let recorder = Arc::new(RecordingSink::default());
    let _scope = SinkScope::install(recording_sink(&recorder));

    let (inference_base, inference_captured) = spawn_server(vec![
        MockResponse::json(401, json!({"error": "unauthorized"})),
        MockResponse::json(401, json!({"error": "unauthorized"})),
    ])
    .await;
    let (auth_base, auth_captured) = spawn_server(vec![MockResponse::json(
        200,
        json!({
            "access_token": "new-access",
            "refresh_token": "new-refresh",
            "id_token": id_token_with_account("acct-1"),
            "expires_in": 3600
        }),
    )])
    .await;
    let auth_client = OpenAiAccountDeviceClient::with_endpoints(
        format!("{auth_base}/unused"),
        format!("{auth_base}/unused"),
        format!("{auth_base}/oauth/token"),
    );
    let current = credential("old-access", "old-refresh", "acct-1", NOW + 10);
    let client = CodexResponsesClient::with_auth_client(
        current,
        &format!("{inference_base}/backend-api/codex"),
        auth_client,
    );

    let err = match client.chat(make_request("gpt-5.1-codex")).await {
        Ok(_) => panic!("a still-unauthorized retry must fail"),
        Err(err) => err,
    };
    let text = format!("{err:#}");
    assert!(text.contains("/provider"), "error names /provider: {text}");
    assert!(
        text.contains(OPENAI_ACCOUNT_PROVIDER_ID),
        "error names the provider: {text}"
    );
    assert_eq!(
        captured_requests(&inference_captured).len(),
        2,
        "only one retry, never a second refresh loop"
    );
    assert_eq!(captured_requests(&auth_captured).len(), 1);
    assert_eq!(
        recorder.calls().len(),
        1,
        "the successful refresh is persisted even when the retry fails"
    );
}

#[tokio::test]
async fn test_provider_create_client_rejects_malformed_credential_with_guidance() {
    let provider = OpenAiAccountProvider::new();
    match provider
        .create_client("not-a-credential", None, &HashMap::new())
        .await
    {
        Ok(_) => panic!("a malformed credential must be rejected"),
        Err(err) => {
            let text = format!("{err:#}");
            assert!(text.contains("/provider"), "error names /provider: {text}");
            assert!(
                text.contains(OPENAI_ACCOUNT_PROVIDER_ID),
                "error names the provider: {text}"
            );
        }
    }
}
