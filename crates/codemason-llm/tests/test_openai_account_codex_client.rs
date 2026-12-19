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
    ChatContent, ChatMessage, ChatRequest, ContentPart, LlmClient, StreamEvent, ToolDefinition,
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
async fn test_codex_client_maps_item_id_only_deltas_to_parallel_call_ids() {
    // The Responses wire names the call (`call_...`) only on the added item;
    // the argument delta and done frames carry `item_id` (`fc_...`) alone.
    // Requiring `call_id` on those frames dropped every argument of a parallel
    // tool call, so each call reached the loop with empty arguments
    // ("missing required parameter").
    let frames = sse_body(&[
        json!({
            "type": "response.output_item.added",
            "item": {"type": "function_call", "id": "fc_1", "call_id": "call_1", "name": "new_agent"}
        }),
        json!({
            "type": "response.output_item.added",
            "item": {"type": "function_call", "id": "fc_2", "call_id": "call_2", "name": "new_agent"}
        }),
        json!({
            "type": "response.function_call_arguments.delta",
            "item_id": "fc_1",
            "delta": "{\"agent\":"
        }),
        json!({
            "type": "response.function_call_arguments.delta",
            "item_id": "fc_2",
            "delta": "{\"agent\":\"build\","
        }),
        json!({
            "type": "response.function_call_arguments.delta",
            "item_id": "fc_1",
            "delta": "\"explore\"}"
        }),
        json!({
            "type": "response.function_call_arguments.delta",
            "item_id": "fc_2",
            "delta": "\"task\":\"x\"}"
        }),
        json!({
            "type": "response.function_call_arguments.done",
            "item_id": "fc_1",
            "arguments": "{\"agent\":\"explore\"}"
        }),
        json!({
            "type": "response.function_call_arguments.done",
            "item_id": "fc_2",
            "arguments": "{\"agent\":\"build\",\"task\":\"x\"}"
        }),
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

    let args_for = |id: &str| -> String {
        events
            .iter()
            .filter_map(|event| match event {
                StreamEvent::ToolCallDelta {
                    id: call,
                    args_json,
                } if call == id => Some(args_json.as_str()),
                _ => None,
            })
            .collect()
    };
    assert_eq!(args_for("call_1"), "{\"agent\":\"explore\"}");
    assert_eq!(args_for("call_2"), "{\"agent\":\"build\",\"task\":\"x\"}");
    for id in ["call_1", "call_2"] {
        assert!(
            events.iter().any(|event| matches!(
                event,
                StreamEvent::ToolCallEnd { id: ended } if ended == id
            )),
            "tool call end missing for {id}: {events:?}"
        );
    }
}

#[tokio::test]
async fn test_codex_client_response_incomplete_finishes_as_length() {
    // A reply cut off by the provider (here `max_output_tokens` spent while
    // reasoning) used to leave the stream with no Finish at all, so the session
    // loop reported an unexplained "truncation" with an empty reply.
    let frames = sse_body(&[
        json!({"type": "response.created", "response": {}}),
        json!({
            "type": "response.incomplete",
            "response": {
                "status": "incomplete",
                "incomplete_details": {"reason": "max_output_tokens"}
            }
        }),
    ]);
    let (base, _captured) = spawn_server(vec![MockResponse::sse(frames)]).await;
    let client = CodexResponsesClient::new(
        credential("access", "refresh", "acct-1", NOW + 3600),
        &format!("{base}/backend-api/codex"),
    );
    let events = drain(
        client
            .chat(make_request("gpt-5.6-luna"))
            .await
            .expect("chat succeeds"),
    )
    .await;

    assert!(
        events.iter().any(|event| matches!(
            event,
            StreamEvent::Finish {
                reason: FinishReason::Length
            }
        )),
        "an incomplete response must finish as Length: {events:?}"
    );
}

#[tokio::test]
async fn test_codex_client_zero_usage_incomplete_is_a_refusal_not_a_truncation() {
    // The ChatGPT Codex backend answers a request it refuses to process with
    // HTTP 200 and a terminal `response.incomplete` whose usage is all zeros
    // and whose output array is empty. That is a rejection of the request, not
    // a cut reply: a real `max_output_tokens` truncation always reports non-zero
    // usage. Reporting it as Length made the session loop retry with reasoning
    // off and then tell the user the "reply may be incomplete".
    let frames = sse_body(&[
        json!({"type": "response.created", "response": {}}),
        json!({
            "type": "response.incomplete",
            "response": {
                "status": "incomplete",
                "incomplete_details": {"reason": "max_output_tokens"},
                "usage": {"input_tokens": 0, "output_tokens": 0},
                "output": []
            }
        }),
    ]);
    let (base, _captured) = spawn_server(vec![MockResponse::sse(frames)]).await;
    let client = CodexResponsesClient::new(
        credential("access", "refresh", "acct-1", NOW + 3600),
        &format!("{base}/backend-api/codex"),
    );
    let events = drain(
        client
            .chat(make_request("gpt-5.6-luna"))
            .await
            .expect("chat succeeds"),
    )
    .await;

    assert!(
        events.iter().any(|event| matches!(
            event,
            StreamEvent::Error { message } if message.contains("refused the request")
        )),
        "a zero-usage incomplete must surface as a refusal error: {events:?}"
    );
    assert!(
        !events.iter().any(|event| matches!(
            event,
            StreamEvent::Finish {
                reason: FinishReason::Length
            }
        )),
        "a refusal must not be reported as a length truncation: {events:?}"
    );
}

#[tokio::test]
async fn test_codex_client_incomplete_with_usage_still_finishes_as_length() {
    // A real truncation reports the tokens it used: reading those non-zero
    // numbers must keep the Length finish it always had.
    let frames = sse_body(&[
        json!({"type": "response.created", "response": {}}),
        json!({
            "type": "response.incomplete",
            "response": {
                "status": "incomplete",
                "incomplete_details": {"reason": "max_output_tokens"},
                "usage": {"input_tokens": 120_000, "output_tokens": 4_096}
            }
        }),
    ]);
    let (base, _captured) = spawn_server(vec![MockResponse::sse(frames)]).await;
    let client = CodexResponsesClient::new(
        credential("access", "refresh", "acct-1", NOW + 3600),
        &format!("{base}/backend-api/codex"),
    );
    let events = drain(
        client
            .chat(make_request("gpt-5.6-luna"))
            .await
            .expect("chat succeeds"),
    )
    .await;

    assert!(
        events.iter().any(|event| matches!(
            event,
            StreamEvent::Finish {
                reason: FinishReason::Length
            }
        )),
        "a real truncation must still finish as Length: {events:?}"
    );
    assert!(
        events.iter().any(|event| matches!(
            event,
            StreamEvent::Usage {
                input_tokens: 120_000,
                output_tokens: 4_096
            }
        )),
        "a cut reply reports the tokens it used: {events:?}"
    );
}

#[tokio::test]
async fn test_codex_client_output_item_done_alone_opens_the_call() {
    // A backend that announces the function-call item only in
    // `output_item.done` must still open the call: without a start the loop has
    // no pending call and drops the arguments and the end that follow.
    let frames = sse_body(&[
        json!({"type": "response.created", "response": {}}),
        json!({
            "type": "response.output_item.done",
            "item": {
                "type": "function_call",
                "id": "fc_1",
                "call_id": "call_1",
                "name": "read",
                "arguments": "{\"path\":\"a.txt\"}"
            }
        }),
        json!({"type": "response.completed", "response": {"usage": {"input_tokens": 5, "output_tokens": 3}}}),
    ]);
    let (base, _captured) = spawn_server(vec![MockResponse::sse(frames)]).await;
    let client = CodexResponsesClient::new(
        credential("access", "refresh", "acct-1", NOW + 3600),
        &format!("{base}/backend-api/codex"),
    );
    let events = drain(
        client
            .chat(make_request("gpt-5.6-luna"))
            .await
            .expect("chat succeeds"),
    )
    .await;

    assert!(
        events.iter().any(|event| matches!(
            event,
            StreamEvent::ToolCallStart { id, name } if id == "call_1" && name == "read"
        )),
        "the done item must open the call: {events:?}"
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
    assert_eq!(args, "{\"path\":\"a.txt\"}");
    assert!(
        events
            .iter()
            .any(|event| matches!(event, StreamEvent::ToolCallEnd { id } if id == "call_1")),
        "the done item must end the call: {events:?}"
    );
}

#[tokio::test]
async fn test_codex_client_done_frame_completes_the_arguments_after_deltas() {
    // An empty or partial delta must not stop the done frame from supplying
    // the rest of the arguments.
    for (deltas, expected) in [
        (vec![""], "{\"path\":\"a.txt\"}"),
        (vec!["{\"pa"], "{\"path\":\"a.txt\"}"),
    ] {
        let mut frames = vec![
            json!({"type": "response.created", "response": {}}),
            json!({
                "type": "response.output_item.added",
                "item": {"type": "function_call", "id": "fc_1", "call_id": "call_1", "name": "read"}
            }),
        ];
        for delta in deltas {
            frames.push(json!({
                "type": "response.function_call_arguments.delta",
                "item_id": "fc_1",
                "delta": delta
            }));
        }
        frames.push(json!({
            "type": "response.output_item.done",
            "item": {
                "type": "function_call",
                "id": "fc_1",
                "call_id": "call_1",
                "name": "read",
                "arguments": "{\"path\":\"a.txt\"}"
            }
        }));
        frames.push(json!({
            "type": "response.completed",
            "response": {"usage": {"input_tokens": 5, "output_tokens": 3}}
        }));
        let (base, _captured) = spawn_server(vec![MockResponse::sse(sse_body(&frames))]).await;
        let client = CodexResponsesClient::new(
            credential("access", "refresh", "acct-1", NOW + 3600),
            &format!("{base}/backend-api/codex"),
        );
        let events = drain(
            client
                .chat(make_request("gpt-5.6-luna"))
                .await
                .expect("chat succeeds"),
        )
        .await;
        let args: String = events
            .iter()
            .filter_map(|event| match event {
                StreamEvent::ToolCallDelta { id, args_json } if id == "call_1" => {
                    Some(args_json.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(args, expected);
    }
}

#[tokio::test]
async fn test_codex_client_call_id_from_the_item_map_wins_over_a_frame_call_id() {
    // `output_item.added` named no `call_id`, so the start is keyed by the item
    // id; a done frame naming both the item and a different `call_id` must
    // still resolve to the id the call was opened with.
    let frames = sse_body(&[
        json!({"type": "response.created", "response": {}}),
        json!({
            "type": "response.output_item.added",
            "item": {"type": "function_call", "id": "fc_1", "name": "read"}
        }),
        json!({
            "type": "response.function_call_arguments.done",
            "item_id": "fc_1",
            "call_id": "call_1",
            "arguments": "{\"path\":\"a\"}"
        }),
        json!({"type": "response.completed", "response": {"usage": {"input_tokens": 5, "output_tokens": 3}}}),
    ]);
    let (base, _captured) = spawn_server(vec![MockResponse::sse(frames)]).await;
    let client = CodexResponsesClient::new(
        credential("access", "refresh", "acct-1", NOW + 3600),
        &format!("{base}/backend-api/codex"),
    );
    let events = drain(
        client
            .chat(make_request("gpt-5.6-luna"))
            .await
            .expect("chat succeeds"),
    )
    .await;

    assert!(
        events
            .iter()
            .any(|event| matches!(event, StreamEvent::ToolCallStart { id, .. } if id == "fc_1")),
        "the start is keyed by the item id: {events:?}"
    );
    let args: String = events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::ToolCallDelta { id, args_json } if id == "fc_1" => {
                Some(args_json.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(args, "{\"path\":\"a\"}");
    assert!(
        events
            .iter()
            .any(|event| matches!(event, StreamEvent::ToolCallEnd { id } if id == "fc_1")),
        "the end is keyed by the item id: {events:?}"
    );
}

#[tokio::test]
async fn test_codex_client_incomplete_without_usage_or_output_is_a_length_cut() {
    // Only present, zero usage counters beside a present, empty `output` array
    // prove the request was refused before processing. `"usage": null` (the key
    // exists, the object does not) and an incomplete frame that omits `output`
    // must keep the truncation reading, not become a fatal refusal.
    for response in [
        json!({
            "status": "incomplete",
            "incomplete_details": {"reason": "max_output_tokens"},
            "usage": null
        }),
        json!({
            "status": "incomplete",
            "incomplete_details": {"reason": "max_output_tokens"},
            "usage": {"input_tokens": 0, "output_tokens": 0}
        }),
    ] {
        let frames = sse_body(&[
            json!({"type": "response.created", "response": {}}),
            json!({"type": "response.incomplete", "response": response}),
        ]);
        let (base, _captured) = spawn_server(vec![MockResponse::sse(frames)]).await;
        let client = CodexResponsesClient::new(
            credential("access", "refresh", "acct-1", NOW + 3600),
            &format!("{base}/backend-api/codex"),
        );
        let events = drain(
            client
                .chat(make_request("gpt-5.6-luna"))
                .await
                .expect("chat succeeds"),
        )
        .await;

        assert!(
            events.iter().any(|event| matches!(
                event,
                StreamEvent::Finish {
                    reason: FinishReason::Length
                }
            )),
            "an incomplete frame without a present empty output array must finish as Length: {events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, StreamEvent::Error { .. })),
            "it must not be reported as a refusal: {events:?}"
        );
    }
}

#[tokio::test]
async fn test_codex_client_content_filter_incomplete_finishes_as_content_filter() {
    // An incomplete response whose `incomplete_details.reason` is
    // `content_filter` is a content filter, not a length cut: the session loop
    // names the reason in its notice, so the two must not collapse into one.
    let frames = sse_body(&[
        json!({"type": "response.created", "response": {}}),
        json!({
            "type": "response.incomplete",
            "response": {
                "status": "incomplete",
                "incomplete_details": {"reason": "content_filter"}
            }
        }),
    ]);
    let (base, _captured) = spawn_server(vec![MockResponse::sse(frames)]).await;
    let client = CodexResponsesClient::new(
        credential("access", "refresh", "acct-1", NOW + 3600),
        &format!("{base}/backend-api/codex"),
    );
    let events = drain(
        client
            .chat(make_request("gpt-5.6-luna"))
            .await
            .expect("chat succeeds"),
    )
    .await;

    assert!(
        events.iter().any(|event| matches!(
            event,
            StreamEvent::Finish {
                reason: FinishReason::ContentFilter
            }
        )),
        "a content-filter incomplete response must finish as ContentFilter: {events:?}"
    );
}

#[tokio::test]
async fn test_codex_client_response_failed_yields_the_provider_error() {
    let frames = sse_body(&[
        json!({"type": "response.created", "response": {}}),
        json!({
            "type": "response.failed",
            "response": {
                "status": "failed",
                "error": {"code": "server_error", "message": "The model is overloaded"}
            }
        }),
    ]);
    let (base, _captured) = spawn_server(vec![MockResponse::sse(frames)]).await;
    let client = CodexResponsesClient::new(
        credential("access", "refresh", "acct-1", NOW + 3600),
        &format!("{base}/backend-api/codex"),
    );
    let events = drain(
        client
            .chat(make_request("gpt-5.6-luna"))
            .await
            .expect("chat succeeds"),
    )
    .await;

    assert!(
        events.iter().any(|event| matches!(
            event,
            StreamEvent::Error { message } if message == "The model is overloaded"
        )),
        "the provider's failure message must be surfaced: {events:?}"
    );
}

#[tokio::test]
async fn test_codex_client_flat_error_frame_yields_its_message() {
    // Codex error frames carry the message flat on the frame; the nested-only
    // read dropped them, which looked like a silent end of stream.
    let frames = sse_body(&[
        json!({"type": "response.created", "response": {}}),
        json!({"type": "error", "code": "rate_limit_exceeded", "message": "Rate limit reached"}),
    ]);
    let (base, _captured) = spawn_server(vec![MockResponse::sse(frames)]).await;
    let client = CodexResponsesClient::new(
        credential("access", "refresh", "acct-1", NOW + 3600),
        &format!("{base}/backend-api/codex"),
    );
    let events = drain(
        client
            .chat(make_request("gpt-5.6-luna"))
            .await
            .expect("chat succeeds"),
    )
    .await;

    assert!(
        events.iter().any(|event| matches!(
            event,
            StreamEvent::Error { message } if message == "Rate limit reached"
        )),
        "a flat error frame's message must be surfaced: {events:?}"
    );
}

#[tokio::test]
async fn test_codex_client_completed_frame_with_failed_status_is_an_error() {
    let frames = sse_body(&[json!({
        "type": "response.completed",
        "response": {
            "status": "failed",
            "error": {"message": "account quota exhausted"}
        }
    })]);
    let (base, _captured) = spawn_server(vec![MockResponse::sse(frames)]).await;
    let client = CodexResponsesClient::new(
        credential("access", "refresh", "acct-1", NOW + 3600),
        &format!("{base}/backend-api/codex"),
    );
    let events = drain(
        client
            .chat(make_request("gpt-5.6-luna"))
            .await
            .expect("chat succeeds"),
    )
    .await;

    assert!(
        events.iter().any(|event| matches!(
            event,
            StreamEvent::Error { message } if message == "account quota exhausted"
        )),
        "a failed status on the completed frame must be an error: {events:?}"
    );
    assert!(
        !events.iter().any(|event| matches!(
            event,
            StreamEvent::Finish {
                reason: FinishReason::Stop
            }
        )),
        "a failed response must not also finish cleanly: {events:?}"
    );
}

#[tokio::test]
async fn test_codex_request_body_omits_sampling_parameters_and_carries_images() {
    let client = CodexResponsesClient::new(
        credential("access", "refresh", "acct-1", NOW + 3600),
        OPENAI_ACCOUNT_CODEX_BASE_URL,
    );
    let mut request = make_request("gpt-5.6-luna");
    request.temperature = Some(0.2);
    request.top_p = Some(0.9);
    request.messages = Arc::new(vec![ChatMessage {
        role: "user".to_string(),
        content: ChatContent::Parts(vec![
            ContentPart::ImageUrl {
                url: "data:image/png;base64,AAA".to_string(),
            },
            ContentPart::Text {
                text: "what is this?".to_string(),
            },
        ]),
    }]);

    let body = client
        .build_request_body(&request)
        .expect("an image request body builds");
    assert!(
        body.get("temperature").is_none(),
        "the Codex backend rejects temperature: {body}"
    );
    assert!(
        body.get("top_p").is_none(),
        "the Codex backend rejects sampling parameters: {body}"
    );
    let input = body["input"].as_array().expect("input is an array");
    assert_eq!(input[0]["role"], "user");
    let content = input[0]["content"].as_array().expect("content is an array");
    assert!(
        content.iter().any(|part| part["type"] == "input_image"
            && part["image_url"] == "data:image/png;base64,AAA"),
        "the image must be an input_image part: {content:?}"
    );
    assert!(
        content
            .iter()
            .any(|part| part["type"] == "input_text" && part["text"] == "what is this?"),
        "the text beside the image must be an input_text part: {content:?}"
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
