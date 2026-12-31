//! The figures of an Ollama Cloud account. Every server here is on 127.0.0.1:
//! nothing asks Ollama.

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use codemason_agent::cost::ollama_account::{AccountError, OllamaAccount, fetch, render};
use serde_json::{Value, json};
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "not-a-real-key-4711";
const UNAVAILABLE: &str = "Ollama account figures not available";

/// Longer than any answer of a server on this machine takes.
const PATIENCE: Duration = Duration::from_secs(30);

/// The balance of a plan with credits.
fn credits() -> Value {
    json!({
        "included": {
            "balance_usd": 72.5,
            "allowance_usd": 100,
            "period": {"from": "2026-12-01T00:00:00Z", "until": "2027-01-01T00:00:00Z"}
        },
        "purchased": {"balance_usd": 25}
    })
}

/// The balance of an older plan.
fn limits() -> Value {
    json!({
        "included": {
            "session": {"remaining_percent": 75, "resets_at": "2026-12-31T15:00:00Z"},
            "weekly": {"remaining_percent": 40, "resets_at": "2027-01-04T00:00:00Z"}
        },
        "purchased": {"balance_usd": 25}
    })
}

fn usage(usd: f64) -> Value {
    json!({
        "range": "24h",
        "scope": "self",
        "granularity": "hour",
        "from": "2026-12-30T12:00:00Z",
        "until": "2026-12-31T12:00:00Z",
        "totals": {"request_count": 3, "usage_usd": usd, "input_tokens": 900, "output_tokens": 80},
        "buckets": []
    })
}

fn ok(body: &Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(body)
}

/// A server with these answers, which it gives only to who sends the key.
async fn server(balance: ResponseTemplate, usage: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    let bearer = format!("Bearer {KEY}");
    Mock::given(method("GET"))
        .and(path("/api/balance"))
        .and(header("authorization", bearer.as_str()))
        .respond_with(balance)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/usage"))
        .and(query_param("range", "24h"))
        .and(header("authorization", bearer.as_str()))
        .respond_with(usage)
        .mount(&server)
        .await;
    server
}

async fn asked(server: &MockServer) -> Result<OllamaAccount, AccountError> {
    fetch(KEY, &server.uri(), PATIENCE).await
}

#[tokio::test]
async fn test_credit_and_the_last_day() {
    let server = server(ok(&credits()), ok(&usage(0.02))).await;
    assert_eq!(
        render(&asked(&server).await),
        "Ollama account: $72.50 of $100.00 included credit left, $25.00 purchased\n\
         Ollama total, last 24 hours, all programs: $0.02\n"
    );
}

#[tokio::test]
async fn test_older_plan_has_percentages() {
    let server = server(ok(&limits()), ok(&usage(0.02))).await;
    assert_eq!(
        render(&asked(&server).await),
        "Ollama account: 75% of the session and 40% of the week left, $25.00 purchased\n\
         Ollama total, last 24 hours, all programs: $0.02\n"
    );
}

/// A cost above zero never reads as $0, and one that is not reported is left out.
#[tokio::test]
async fn test_total_that_is_tiny_or_missing() {
    let tiny = server(ok(&credits()), ok(&usage(0.001))).await;
    let text = render(&asked(&tiny).await);
    assert!(text.ends_with("all programs: <$0.01\n"), "{text}");

    let missing = json!({"totals": {"request_count": 3}});
    let missing = server(ok(&credits()), ok(&missing)).await;
    let text = render(&asked(&missing).await);
    assert!(text.ends_with("$25.00 purchased\n"), "{text}");
}

/// The two requests run together, so `/cost` waits for the slower one only.
#[tokio::test]
async fn test_requests_run_at_the_same_time() {
    let (short, long) = (Duration::from_millis(1500), Duration::from_secs(2));
    let balance = ok(&credits()).set_delay(long);
    let server = server(balance, ok(&usage(0.02)).set_delay(short)).await;
    let since = Instant::now();
    let account = asked(&server).await.expect("the figures");
    let took = since.elapsed();
    assert_eq!(account.last_24h_usd, Some(0.02));
    assert!(took >= long, "{took:?}");
    assert!(took < long + short / 2, "one after the other: {took:?}");
}

/// The balance is shown also when only the other call fails, or never ends.
#[tokio::test]
async fn test_total_is_left_out_when_only_it_fails() {
    let line = "Ollama account: $72.50 of $100.00 included credit left, $25.00 purchased\n";
    let refused = server(ok(&credits()), ResponseTemplate::new(503)).await;
    assert_eq!(render(&asked(&refused).await), line);

    let slow = ok(&usage(0.02)).set_delay(PATIENCE);
    let slow = server(ok(&credits()), slow).await;
    let since = Instant::now();
    let result = fetch(KEY, &slow.uri(), Duration::from_secs(1)).await;
    assert_eq!(render(&result), line);
    assert!(since.elapsed() < Duration::from_secs(5));
}

/// What is logged while the guard lives.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Log {
    fn start() -> (Self, tracing::subscriber::DefaultGuard) {
        let log = Self::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        (log, tracing::subscriber::set_default(subscriber))
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().expect("log")).into_owned()
    }
}

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("log").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A total that is missing from a good answer is told to the log.
#[tokio::test]
async fn test_missing_total_is_logged() {
    let (log, _guard) = Log::start();
    let without = json!({"totals": {"request_count": 3}, "note": KEY});
    let server = server(ok(&credits()), ok(&without)).await;
    let account = asked(&server).await.expect("the balance");
    assert_eq!(account.last_24h_usd, None);
    let text = log.text();
    let lines: Vec<_> = text.lines().filter(|l| l.contains("usage_usd")).collect();
    assert_eq!(lines.len(), 1, "{text}");
    assert!(lines[0].contains("DEBUG"), "{text}");
    assert!(!text.contains(KEY));
    assert!(!text.contains("request_count"), "the answer is not logged");
}

/// Every failure is the one line, and nothing tells the key, not even when the
/// server sends it back.
#[tokio::test]
async fn test_failures_are_one_line_without_the_key() {
    let (log, _guard) = Log::start();
    let echo = |status| ResponseTemplate::new(status).set_body_string(KEY);
    let wrong_type = json!({"included": KEY, "purchased": {"balance_usd": KEY}});
    for (name, balance) in [
        ("401", echo(401)),
        ("404", echo(404)),
        ("429", echo(429)),
        ("not JSON", echo(200)),
        ("other JSON", ok(&wrong_type)),
        (
            "too large",
            ResponseTemplate::new(200).set_body_string(" ".repeat(2 * 1024 * 1024)),
        ),
    ] {
        let server = server(balance, echo(401)).await;
        let result = asked(&server).await;
        assert_eq!(render(&result), format!("{UNAVAILABLE}\n"), "{name}");
        let error = result.expect_err(name);
        let short = format!("{error} {error:?}");
        let told = format!("{short} {:#}", anyhow::Error::from(error));
        assert!(!told.contains(KEY), "{name}");
    }
    // Only the total fails here, which no one but the log hears of.
    let server = server(ok(&credits()), echo(200)).await;
    assert!(asked(&server).await.is_ok());
    let text = log.text();
    assert!(text.contains("24 hours"), "the failure is logged: {text}");
    assert!(!text.contains(KEY));
}

#[tokio::test]
async fn test_server_that_never_answers() {
    // It takes connections, but nobody reads them.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!("http://{}", silent.local_addr().expect("address"));
    let since = Instant::now();
    let result = fetch(KEY, &base, Duration::from_millis(300)).await;
    assert!(since.elapsed() < Duration::from_secs(5));
    assert_eq!(render(&result), format!("{UNAVAILABLE}\n"));
    assert!(!format!("{result:?}").contains(KEY));
}

/// The key stays with the server that it is for.
#[tokio::test]
async fn test_redirects_are_not_followed() {
    let other = server(ok(&credits()), ok(&usage(0.02))).await;
    let to = |path: &str| {
        let location = format!("{}{path}", other.uri());
        ResponseTemplate::new(307).insert_header("location", location)
    };
    let server = server(to("/api/balance"), to("/api/usage?range=24h")).await;
    let result = asked(&server).await;
    assert_eq!(render(&result), format!("{UNAVAILABLE}\n"));
    let received = other.received_requests().await.expect("recording");
    assert!(received.is_empty());
}
