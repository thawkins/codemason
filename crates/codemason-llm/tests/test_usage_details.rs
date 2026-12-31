//! What each provider reports about a request beyond its token counts: cached
//! tokens and the provider's own charge.
//!
//! Every test drives the real client of a provider against a local server that
//! sends one recorded reply. Copilot has no public way to point its client at
//! a local server, so its test is in `tests/inline/copilot_tests.rs`.

// Rust 2024 makes `set_var` unsafe; the Bedrock tests set the AWS credentials
// while holding `crate::global_env_lock()`.
#![allow(unsafe_code)]

use std::collections::HashMap;
use std::sync::Arc;

use codemason_llm::Provider;
use codemason_llm::llm::{ChatContent, ChatMessage, ChatRequest, StreamEvent};
use codemason_llm::provider::anthropic::AnthropicProvider;
use codemason_llm::provider::bedrock::BedrockProvider;
use codemason_llm::provider::gemini::GeminiProvider;
use codemason_llm::provider::generic_openai::GenericOpenAiProvider;
use codemason_llm::provider::huggingface::HuggingFaceProvider;
use codemason_llm::provider::ollama_cloud::OllamaCloudProvider;
use codemason_llm::provider::openai_responses::ResponsesApiProvider;
use codemason_llm::provider::openrouter::OpenRouterProvider;
use codemason_llm::provider::xai::XaiProvider;
use futures::StreamExt;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// What a reply reported, summed over its `Usage` events, and each
/// `UsageDetails` as (cache read, cache write, cost).
#[derive(Debug, PartialEq)]
struct Reported {
    input: u64,
    output: u64,
    details: Vec<(u64, u64, Option<f64>)>,
}

/// Shorthand for the expected value of a test.
fn reported(input: u64, output: u64, details: &[(u64, u64, Option<f64>)]) -> Reported {
    Reported {
        input,
        output,
        details: details.to_vec(),
    }
}

/// Serves one reply with `body`; returns the base URL.
async fn serve_once(body: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        // Read the request first so the client never sees a reset.
        let mut request = [0u8; 16384];
        let _ = socket.read(&mut request).await;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}"
        );
        let _ = socket.write_all(response.as_bytes()).await;
        let _ = socket.shutdown().await;
    });
    format!("http://{addr}")
}

/// A one-line request.
fn request(model: &str) -> ChatRequest {
    ChatRequest {
        model: model.to_string(),
        messages: Arc::new(vec![ChatMessage {
            role: "user".to_string(),
            content: ChatContent::Text("hi".to_string()),
        }]),
        tools: Arc::new(vec![]),
        temperature: None,
        top_p: None,
        max_tokens: Some(64),
        system: None,
        options: HashMap::new(),
        session_id: None,
        request_id: None,
        stream_timeout_secs: Some(5),
        thinking: None,
    }
}

/// Sends one request to `provider`, which gets `body` as the reply.
async fn report_of(provider: &dyn Provider, model: &str, body: String) -> Reported {
    let url = serve_once(body).await;
    let options = HashMap::from([
        ("model_id".to_string(), json!(model)),
        // Bedrock takes its address from here.
        ("endpoint_url".to_string(), json!(url)),
    ]);
    let client = provider
        .create_client("fixture-key", Some(&url), &options)
        .await
        .expect("client");
    let stream = client.chat(request(model)).await.expect("chat");
    let events: Vec<StreamEvent> = stream.collect().await;

    let mut found = reported(0, 0, &[]);
    let mut after_usage = false;
    for event in &events {
        match event {
            StreamEvent::Usage {
                input_tokens,
                output_tokens,
            } => {
                found.input += input_tokens;
                found.output += output_tokens;
            }
            StreamEvent::UsageDetails {
                cache_read_tokens,
                cache_write_tokens,
                cost_usd,
            } => {
                assert!(after_usage, "details follow their usage: {events:?}");
                let details = (*cache_read_tokens, *cache_write_tokens, *cost_usd);
                found.details.push(details);
            }
            StreamEvent::Error { message } => panic!("the reply failed: {message}"),
            _ => {}
        }
        after_usage = matches!(event, StreamEvent::Usage { .. });
    }
    found
}

/// The reply of a chat-completions server that ends with `usage`.
fn chat_reply(usage: &Value) -> String {
    let text = json!({"choices": [{"index": 0, "delta": {"content": "ok"}}]});
    let finish = json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]});
    let usage = json!({"choices": [], "usage": usage});
    format!("data: {text}\n\ndata: {finish}\n\ndata: {usage}\n\ndata: [DONE]\n\n")
}

/// The reply of a server that names the type of each event on its own line.
fn typed_reply(events: &[(&str, Value)]) -> String {
    events
        .iter()
        .map(|(name, data)| format!("event: {name}\ndata: {data}\n\n"))
        .collect()
}

/// An Anthropic reply whose prompt is reported as `usage`.
fn anthropic_reply(usage: &Value) -> String {
    typed_reply(&[
        ("message_start", json!({"message": {"usage": usage}})),
        (
            "message_delta",
            json!({"delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 5}}),
        ),
    ])
}

/// Runs [`report_of`] for Bedrock, which needs AWS credentials to sign with.
/// The runtime is its own, so the lock is not held across an await.
fn bedrock_report(model: &str, body: String) -> Reported {
    let _guard = crate::global_env_lock();
    let variables = [
        ("AWS_ACCESS_KEY_ID", "AKIAFIXTUREREADONLY"),
        ("AWS_SECRET_ACCESS_KEY", "fixture-secret-read-only"),
        ("AWS_BEDROCK_REGION", "us-east-1"),
    ];
    for (name, value) in variables {
        // SAFETY: exclusive access to the AWS_* variables via the crate env lock.
        unsafe { std::env::set_var(name, value) };
    }
    let found = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(report_of(&BedrockProvider, model, body));
    for (name, _) in variables {
        // SAFETY: exclusive access to the AWS_* variables via the crate env lock.
        unsafe { std::env::remove_var(name) };
    }
    found
}

#[tokio::test]
async fn test_usage_details_ollama_cloud() {
    let reply = |mut done: Value| {
        done["done"] = json!(true);
        format!("{}\n{done}\n", json!({"message": {"content": "ok"}}))
    };
    let provider = OllamaCloudProvider::new();

    let cached =
        json!({"prompt_eval_count": 1000, "prompt_eval_cached_count": 800, "eval_count": 5});
    let found = report_of(&provider, "m", reply(cached)).await;
    assert_eq!(found, reported(1000, 5, &[(800, 0, None)]));

    let plain = json!({"prompt_eval_count": 1000, "eval_count": 5});
    let found = report_of(&provider, "m", reply(plain)).await;
    assert_eq!(found, reported(1000, 5, &[]));
}

/// Anthropic reports the cached parts apart; the input must be the whole prompt.
#[tokio::test]
async fn test_usage_details_anthropic() {
    let cached = json!({
        "input_tokens": 100, "cache_read_input_tokens": 800, "cache_creation_input_tokens": 50,
    });
    let found = report_of(&AnthropicProvider, "claude-x", anthropic_reply(&cached)).await;
    assert_eq!(found, reported(950, 5, &[(800, 50, None)]));

    let plain = json!({"input_tokens": 100});
    let found = report_of(&AnthropicProvider, "claude-x", anthropic_reply(&plain)).await;
    assert_eq!(found, reported(100, 5, &[]));
}

/// Claude on Bedrock answers in the shape of Anthropic.
#[test]
fn test_usage_details_bedrock_anthropic() {
    let model = "anthropic.claude-sonnet-4-20250514-v1:0";
    let cached = json!({
        "input_tokens": 100, "cache_read_input_tokens": 800, "cache_creation_input_tokens": 50,
    });
    let found = bedrock_report(model, anthropic_reply(&cached));
    assert_eq!(found, reported(950, 5, &[(800, 50, None)]));

    let found = bedrock_report(model, anthropic_reply(&json!({"input_tokens": 100})));
    assert_eq!(found, reported(100, 5, &[]));
}

/// Converse reports the prompt in `metadata`, together with the output. Our
/// decoder also knows it from `messageStart`. Either way it counts once.
#[test]
fn test_usage_details_bedrock_converse() {
    let model = "amazon.nova-pro-v1:0";
    let reply = |start: Value, usage: Value| {
        typed_reply(&[
            ("messageStart", start),
            ("messageStop", json!({"stopReason": "end_turn"})),
            ("metadata", json!({"usage": usage})),
        ])
    };
    let cached = json!({
        "inputTokens": 100, "outputTokens": 5,
        "cacheReadInputTokens": 800, "cacheWriteInputTokens": 50,
    });
    let role = json!({"role": "assistant"});

    let found = bedrock_report(model, reply(role.clone(), cached.clone()));
    assert_eq!(found, reported(950, 5, &[(800, 50, None)]));

    let twice = json!({"role": "assistant", "usage": cached});
    let found = bedrock_report(model, reply(twice, cached));
    assert_eq!(found, reported(950, 5, &[(800, 50, None)]));

    let found = bedrock_report(
        model,
        reply(role, json!({"inputTokens": 100, "outputTokens": 5})),
    );
    assert_eq!(found, reported(100, 5, &[]));
}

/// A finished reply and a cut one both report their usage.
#[tokio::test]
async fn test_usage_details_openai_responses() {
    for status in ["completed", "incomplete"] {
        let kind = format!("response.{status}");
        let reply = |usage: Value| {
            let response = json!({"status": status, "usage": usage});
            typed_reply(&[(&kind, json!({"type": kind, "response": response}))])
        };
        let cached = json!({
            "input_tokens": 1000, "output_tokens": 5,
            "input_tokens_details": {"cached_tokens": 800, "cache_write_tokens": 50},
        });
        let found = report_of(&ResponsesApiProvider, "gpt-5.6", reply(cached)).await;
        assert_eq!(found, reported(1000, 5, &[(800, 50, None)]), "{status}");

        let plain = json!({"input_tokens": 1000, "output_tokens": 5});
        let found = report_of(&ResponsesApiProvider, "gpt-5.6", reply(plain)).await;
        assert_eq!(found, reported(1000, 5, &[]), "{status}");
    }
}

/// A server whose charge has an unknown unit reports cached tokens only.
#[tokio::test]
async fn test_usage_details_openai_compatible_chat() {
    let providers: [&dyn Provider; 2] = [&GenericOpenAiProvider, &HuggingFaceProvider];
    for provider in providers {
        let id = provider.id();
        let cached = json!({
            "prompt_tokens": 1000, "completion_tokens": 5,
            "prompt_tokens_details": {"cached_tokens": 800}, "cost": 9.99,
        });
        let found = report_of(provider, "org/m", chat_reply(&cached)).await;
        assert_eq!(found, reported(1000, 5, &[(800, 0, None)]), "{id}");

        let priced = json!({
            "prompt_tokens": 1000, "completion_tokens": 5,
            "cost": 9.99, "cost_in_usd_ticks": 158_500,
        });
        let found = report_of(provider, "org/m", chat_reply(&priced)).await;
        assert_eq!(found, reported(1000, 5, &[]), "{id}");
    }
}

/// Gemini counts the thinking tokens apart from the output.
#[tokio::test]
async fn test_usage_details_gemini() {
    let reply = |totals: &[Value]| -> String {
        let line = |usage| json!({"candidates": [], "usageMetadata": usage}).to_string() + "\n";
        totals.iter().map(line).collect()
    };
    let provider = GeminiProvider;

    let first =
        json!({"promptTokenCount": 1000, "cachedContentTokenCount": 800, "thoughtsTokenCount": 12});
    let last = json!({
        "promptTokenCount": 1000, "cachedContentTokenCount": 800,
        "candidatesTokenCount": 5, "thoughtsTokenCount": 20,
    });
    let found = report_of(&provider, "gemini-x", reply(&[first, last])).await;
    assert_eq!(found, reported(1000, 25, &[(800, 0, None)]));

    let plain = json!({"promptTokenCount": 1000, "candidatesTokenCount": 5});
    let found = report_of(&provider, "gemini-x", reply(&[plain])).await;
    assert_eq!(found, reported(1000, 5, &[]));
}

/// With the user's own key, `cost` is only the fee of OpenRouter. A free model
/// has a charge, and it is zero.
#[tokio::test]
async fn test_usage_details_openrouter_charge() {
    let cases = [
        (
            json!({"cost": 0.0123, "is_byok": false}),
            vec![(0, 0, Some(0.0123))],
        ),
        (json!({"cost": 0.0123}), vec![(0, 0, Some(0.0123))]),
        (
            json!({"cost": 0, "is_byok": false}),
            vec![(0, 0, Some(0.0))],
        ),
        (json!({"cost": 0.0006, "is_byok": true}), vec![]),
        (
            json!({
                "cost": 0.0006, "is_byok": true, "prompt_tokens_details": {"cached_tokens": 800},
            }),
            vec![(800, 0, None)],
        ),
        (json!({"cost": null}), vec![]),
        (json!({}), vec![]),
    ];
    for (mut usage, details) in cases {
        usage["prompt_tokens"] = json!(1000);
        usage["completion_tokens"] = json!(5);
        let found = report_of(&OpenRouterProvider::new(), "org/m", chat_reply(&usage)).await;
        assert_eq!(found, reported(1000, 5, &details), "{usage}");
    }
}

#[tokio::test]
async fn test_usage_details_xai_charge() {
    let priced = json!({
        "prompt_tokens": 1000, "completion_tokens": 5, "cost_in_usd_ticks": 158_500, "cost": 9.99,
    });
    let found = report_of(&XaiProvider, "grok-4", chat_reply(&priced)).await;
    assert_eq!(found, reported(1000, 5, &[(0, 0, Some(0.000_015_85))]));

    let plain = json!({"prompt_tokens": 1000, "completion_tokens": 5});
    let found = report_of(&XaiProvider, "grok-4", chat_reply(&plain)).await;
    assert_eq!(found, reported(1000, 5, &[]));
}

/// xAI counts reasoning apart from the completion; the total shows whether it
/// does so in this reply.
#[tokio::test]
async fn test_usage_details_xai_reasoning() {
    let details = json!({"reasoning_tokens": 110});
    let cases = [
        (json!({"total_tokens": 151}), 119),
        // Already inside the completion.
        (json!({"total_tokens": 41}), 9),
        (json!({}), 9),
    ];
    for (mut usage, output) in cases {
        usage["prompt_tokens"] = json!(32);
        usage["completion_tokens"] = json!(9);
        usage["completion_tokens_details"] = details.clone();
        let found = report_of(&XaiProvider, "grok-4", chat_reply(&usage)).await;
        assert_eq!(found, reported(32, output, &[]), "{usage}");
    }
}

/// Only xAI is known to count reasoning apart.
#[tokio::test]
async fn test_usage_details_reasoning_of_other_chat_servers_is_not_added() {
    let usage = json!({
        "prompt_tokens": 32, "completion_tokens": 9, "total_tokens": 151,
        "completion_tokens_details": {"reasoning_tokens": 110},
    });
    let found = report_of(&GenericOpenAiProvider, "m", chat_reply(&usage)).await;
    assert_eq!(found, reported(32, 9, &[]));
}

/// The final totals of a Gemini reply show whether the thinking tokens are
/// already inside the output. An early chunk does not decide it.
#[tokio::test]
async fn test_usage_details_gemini_total_decides_on_thoughts() {
    let last = |total: u64| {
        json!({
            "promptTokenCount": 1000, "candidatesTokenCount": 5,
            "thoughtsTokenCount": 20, "totalTokenCount": total,
        })
    };
    let early = json!({"promptTokenCount": 1000, "totalTokenCount": 1000});
    for (total, output) in [(1025, 25), (1005, 5)] {
        let lines = [&early, &last(total)]
            .map(|usage| json!({"candidates": [], "usageMetadata": usage}).to_string() + "\n");
        let found = report_of(&GeminiProvider, "gemini-x", lines.concat()).await;
        assert_eq!(found, reported(1000, output, &[]), "total {total}");
    }
}

/// A `messageStart` whose usage has no input leaves the prompt to `metadata`.
#[test]
fn test_usage_details_bedrock_converse_empty_start_usage() {
    let usage = json!({"inputTokens": 100, "outputTokens": 5, "cacheReadInputTokens": 800});
    let reply = typed_reply(&[
        ("messageStart", json!({"usage": {"outputTokens": 1}})),
        ("messageStop", json!({"stopReason": "end_turn"})),
        ("metadata", json!({"usage": usage})),
    ]);
    let found = bedrock_report("amazon.nova-pro-v1:0", reply);
    assert_eq!(found, reported(900, 5, &[(800, 0, None)]));
}

/// A charge below zero is no charge.
#[tokio::test]
async fn test_usage_details_negative_charge_is_not_reported() {
    let usage = json!({
        "prompt_tokens": 1000, "completion_tokens": 5, "cost": -0.5, "cost_in_usd_ticks": -1,
    });
    let openrouter = OpenRouterProvider::new();
    let providers: [&dyn Provider; 2] = [&openrouter, &XaiProvider];
    for provider in providers {
        let found = report_of(provider, "org/m", chat_reply(&usage)).await;
        assert_eq!(found, reported(1000, 5, &[]), "{}", provider.id());
    }
}
