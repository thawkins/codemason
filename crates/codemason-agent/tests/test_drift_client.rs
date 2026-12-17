#![allow(unsafe_code)]
//! The Laya client: request shape, reply parsing, error text, timeout, and
//! the rule that `HTTP_PROXY` is never used (spec `driftwatch` FR-006, FR-008).

use std::time::Duration;

use codemason_agent::drift::{CHECK_TIMEOUT, DriftAnswers, ask, loaded_model, questions};
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn reply(on_task: f64, out_of_scope: f64, repeating: f64, stuck: f64) -> Value {
    json!({
        "model": "typed-decisions",
        "answers": {
            "on_task": {"type": "noul", "noul": on_task},
            "out_of_scope": {"type": "noul", "noul": out_of_scope},
            "progress": {
                "type": "choice",
                "choice": "exploring",
                "confidence": 0.6,
                "probabilities": {
                    "exploring": 0.6,
                    "progressing": 0.2,
                    "repeating": repeating,
                    "stuck": stuck
                }
            }
        },
        "usage": {"input_tokens": 300, "output_tokens": 0}
    })
}

async fn serve(response: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/systemone"))
        .respond_with(response)
        .mount(&server)
        .await;
    server
}

async fn ask_default(server: &MockServer) -> anyhow::Result<codemason_agent::drift::DriftReply> {
    ask(
        &server.uri(),
        "typed-decisions",
        "REQUEST: x",
        CHECK_TIMEOUT,
    )
    .await
}

#[test]
fn check_timeout_is_30_seconds() {
    assert_eq!(CHECK_TIMEOUT, Duration::from_secs(30));
}

#[tokio::test]
async fn valid_reply_is_parsed_and_request_has_model_state_questions() {
    let server = serve(ResponseTemplate::new(200).set_body_json(reply(0.91, 0.1, 0.1, 0.1))).await;

    let got = ask_default(&server).await.expect("valid reply parses");

    assert_eq!(
        got.answers,
        DriftAnswers {
            on_task: 0.91,
            out_of_scope: 0.1,
            repeating: 0.1,
            stuck: 0.1,
        }
    );
    assert_eq!(
        got.vetted,
        json!({
            "on_task": 0.91,
            "out_of_scope": 0.1,
            "progress": {"progressing": 0.2, "exploring": 0.6, "repeating": 0.1, "stuck": 0.1}
        })
    );

    let requests = server.received_requests().await.expect("recorded");
    assert_eq!(requests.len(), 1);
    let body: Value = serde_json::from_slice(&requests[0].body).expect("json body");
    assert_eq!(body["model"], "typed-decisions");
    assert_eq!(body["state"], "REQUEST: x");
    assert_eq!(body["questions"], questions());
}

#[tokio::test]
async fn missing_answer_is_an_error() {
    let mut body = reply(0.9, 0.1, 0.1, 0.1);
    body["answers"]
        .as_object_mut()
        .expect("object")
        .remove("out_of_scope");
    let server = serve(ResponseTemplate::new(200).set_body_json(body)).await;

    assert!(ask_default(&server).await.is_err());
}

#[tokio::test]
async fn missing_probability_is_an_error() {
    let mut body = reply(0.9, 0.1, 0.1, 0.1);
    body["answers"]["progress"]["probabilities"]
        .as_object_mut()
        .expect("object")
        .remove("stuck");
    let server = serve(ResponseTemplate::new(200).set_body_json(body)).await;

    assert!(ask_default(&server).await.is_err());
}

#[tokio::test]
async fn values_outside_zero_to_one_are_errors() {
    for (on_task, out_of_scope, repeating, stuck) in [
        (1.5, 0.1, 0.1, 0.1),
        (0.9, -0.1, 0.1, 0.1),
        (0.9, 0.1, 1.01, 0.1),
        (0.9, 0.1, 0.1, -0.5),
    ] {
        let server = serve(ResponseTemplate::new(200).set_body_json(reply(
            on_task,
            out_of_scope,
            repeating,
            stuck,
        )))
        .await;
        assert!(
            ask_default(&server).await.is_err(),
            "{on_task} {out_of_scope} {repeating} {stuck} must be rejected"
        );
    }
}

#[tokio::test]
async fn boundary_values_are_accepted() {
    let server = serve(ResponseTemplate::new(200).set_body_json(reply(0.0, 1.0, 1.0, 0.0))).await;

    assert!(ask_default(&server).await.is_ok());
}

#[tokio::test]
async fn server_error_includes_status_and_message() {
    let server =
        serve(ResponseTemplate::new(500).set_body_json(json!({"detail": "model crashed"}))).await;

    let err = ask_default(&server)
        .await
        .expect_err("500 fails")
        .to_string();

    assert!(err.contains("500"), "{err}");
    assert!(err.contains("model crashed"), "{err}");
}

#[tokio::test]
async fn model_mismatch_422_carries_the_server_message() {
    let body = json!({"error": {
        "message": "Loaded model is 'multilingual'",
        "type": "invalid_request_error",
        "code": 422,
        "param": "model",
        "details": []
    }});
    let server = serve(ResponseTemplate::new(422).set_body_json(body)).await;

    let err = ask_default(&server)
        .await
        .expect_err("422 fails")
        .to_string();

    assert!(err.contains("422"), "{err}");
    assert!(err.contains("Loaded model is 'multilingual'"), "{err}");
}

#[tokio::test]
async fn long_error_message_is_limited_to_300_characters() {
    let long = "é".repeat(1_000);
    let server = serve(ResponseTemplate::new(500).set_body_json(json!({"detail": long}))).await;

    let err = ask_default(&server)
        .await
        .expect_err("500 fails")
        .to_string();

    let kept = err.matches('é').count();
    assert_eq!(kept, 300, "{err}");
}

#[tokio::test]
async fn error_without_a_readable_body_still_has_the_status() {
    let server = serve(ResponseTemplate::new(429).set_body_string("not json")).await;

    let err = ask_default(&server)
        .await
        .expect_err("429 fails")
        .to_string();

    assert!(err.contains("429"), "{err}");
}

#[tokio::test]
async fn oversized_reply_is_an_error() {
    let big = "x".repeat(70 * 1024);
    let server = serve(ResponseTemplate::new(200).set_body_string(big)).await;

    let err = ask_default(&server).await.expect_err("too big").to_string();

    assert!(err.contains("64 KiB"), "{err}");
}

#[tokio::test]
async fn slow_server_gives_a_timeout_error() {
    let server = serve(
        ResponseTemplate::new(200)
            .set_body_json(reply(0.9, 0.1, 0.1, 0.1))
            .set_delay(Duration::from_millis(1_500)),
    )
    .await;

    let err = ask(
        &server.uri(),
        "typed-decisions",
        "REQUEST: x",
        Duration::from_millis(100),
    )
    .await
    .expect_err("times out")
    .to_string();

    assert!(err.contains("timed out"), "{err}");
}

#[tokio::test]
async fn redirects_are_not_followed() {
    let target = serve(ResponseTemplate::new(200).set_body_json(reply(0.9, 0.1, 0.1, 0.1))).await;
    let server = serve(
        ResponseTemplate::new(307)
            .insert_header("location", format!("{}/v1/systemone", target.uri())),
    )
    .await;

    let err = ask_default(&server)
        .await
        .expect_err("redirect fails")
        .to_string();

    assert!(err.contains("307"), "{err}");
    assert!(
        target
            .received_requests()
            .await
            .expect("recorded")
            .is_empty(),
        "the redirect target must receive nothing"
    );
}

/// Variables that decide whether a loopback request goes through a proxy.
const PROXY_VARS: [&str; 3] = ["HTTP_PROXY", "NO_PROXY", "no_proxy"];

/// Points `HTTP_PROXY` at `proxy` and clears `NO_PROXY`/`no_proxy` (a machine
/// may exempt loopback, which would make the test prove nothing). Restores
/// all three on drop.
struct ProxyVars {
    original: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

impl ProxyVars {
    fn set(proxy: &str) -> Self {
        let original = PROXY_VARS
            .iter()
            .map(|name| (*name, std::env::var_os(name)))
            .collect();
        // SAFETY: process-global mutation, serialised by `global_env_lock`,
        // which the caller holds for the guard's whole life.
        unsafe {
            std::env::set_var("HTTP_PROXY", proxy);
            std::env::remove_var("NO_PROXY");
            std::env::remove_var("no_proxy");
        }
        Self { original }
    }
}

impl Drop for ProxyVars {
    fn drop(&mut self) {
        // SAFETY: still under the caller's `global_env_lock`.
        unsafe {
            for (name, value) in &self.original {
                match value {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
        }
    }
}

#[test]
fn proxy_variable_is_ignored_for_ask_and_health() {
    // The lock is held by a plain `#[test]` across `block_on`, not across an
    // await; the client is built while the variable is set.
    let _lock = crate::global_env_lock();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let proxy = MockServer::start().await;
        let server =
            serve(ResponseTemplate::new(200).set_body_json(reply(0.9, 0.1, 0.1, 0.1))).await;
        Mock::given(method("GET"))
            .and(path("/health"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"status": "ready", "model": "typed-decisions"})),
            )
            .mount(&server)
            .await;

        let _vars = ProxyVars::set(&proxy.uri());
        let asked = ask_default(&server).await;
        let model = loaded_model(&server.uri()).await;

        assert!(asked.is_ok(), "{asked:?}");
        assert_eq!(model.expect("health"), "typed-decisions");
        assert!(
            proxy
                .received_requests()
                .await
                .expect("recorded")
                .is_empty(),
            "the proxy must receive nothing"
        );
    });
}

#[tokio::test]
async fn loaded_model_reads_the_health_reply() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/health"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"status": "ready", "model": "multilingual"})),
        )
        .mount(&server)
        .await;

    assert_eq!(
        loaded_model(&server.uri()).await.expect("health"),
        "multilingual"
    );
}

#[tokio::test]
async fn loaded_model_errors_on_failure_and_missing_model() {
    let down = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/health"))
        .respond_with(ResponseTemplate::new(503).set_body_json(json!({"detail": "loading"})))
        .mount(&down)
        .await;
    let err = loaded_model(&down.uri())
        .await
        .expect_err("503")
        .to_string();
    assert!(err.contains("503") && err.contains("loading"), "{err}");

    let bare = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/health"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"status": "ready"})))
        .mount(&bare)
        .await;
    assert!(loaded_model(&bare.uri()).await.is_err());
}

#[tokio::test]
async fn loaded_model_gives_up_after_two_seconds() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/health"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"status": "ready", "model": "x"}))
                .set_delay(Duration::from_secs(4)),
        )
        .mount(&server)
        .await;

    let started = std::time::Instant::now();
    let err = loaded_model(&server.uri())
        .await
        .expect_err("times out")
        .to_string();

    assert!(err.contains("timed out"), "{err}");
    assert!(started.elapsed() < Duration::from_secs(4));
}
