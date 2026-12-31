//! The daily download of the list prices. Every server here is on 127.0.0.1, and
//! many of them misbehave: whatever they do, a refresh ends soon and the prices
//! in use stay.

#![allow(clippy::await_holding_lock)] // the lock pins the process-wide catalog

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use chrono::{DateTime, TimeDelta, Utc};
use codemason_agent::cost::{
    Catalog, RefreshError, RefreshOutcome, RefreshSource, current_catalog, install_catalog,
    last_refresh_failed, next_delay, refresh_once, start,
};
use codemason_config::price_refresh;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const HOUR: Duration = Duration::from_hours(1);

/// The `ETag` of the catalog that a test starts with.
const OLD_ETAG: &str = "\"old\"";

/// The models.dev document with one model at the price `input`.
fn document(input: f64) -> String {
    serde_json::json!({"openai": {"models": {"m": {"cost": {"input": input, "output": 1}}}}})
        .to_string()
}

fn catalog(input: f64, fetched_at: DateTime<Utc>, etag: Option<&str>) -> Catalog {
    let etag = etag.map(str::to_string);
    Catalog::from_models_dev(document(input).as_bytes(), fetched_at, etag).expect("catalog")
}

/// The price of the model in the catalog in use.
fn price() -> Option<f64> {
    let price = current_catalog().price("openai", "m", Utc::now());
    price.map(|price| price.input)
}

fn hours_ago(hours: i64) -> DateTime<Utc> {
    Utc::now() - TimeDelta::hours(hours)
}

/// The catalog in use and its file. It never is the user's own, because a catalog
/// is installed before anything asks for one.
struct Prices {
    file: PathBuf,
    _dir: tempfile::TempDir,
    _lock: MutexGuard<'static, ()>,
}

impl Prices {
    /// Prices of $1 that were fetched two days ago, also in the file.
    fn old() -> Self {
        Self::with(catalog(1.0, hours_ago(48), Some(OLD_ETAG)))
    }

    fn with(catalog: Catalog) -> Self {
        let prices = Self::without_file(catalog);
        prices.save(&current_catalog());
        prices
    }

    fn without_file(catalog: Catalog) -> Self {
        let lock = crate::global_env_lock();
        price_refresh::set_enabled(true);
        install_catalog(catalog);
        let dir = crate::test_temp_dir().expect("temp dir");
        Self {
            file: dir.path().join("price-catalog.json"),
            _dir: dir,
            _lock: lock,
        }
    }

    /// Writes the file, as another process does.
    fn save(&self, catalog: &Catalog) {
        std::fs::write(&self.file, catalog.to_file().expect("json")).expect("write");
    }

    fn saved(&self) -> Option<Catalog> {
        let json = std::fs::read(&self.file).ok()?;
        Some(Catalog::from_file(&json).expect("a readable catalog"))
    }
}

impl Drop for Prices {
    fn drop(&mut self) {
        price_refresh::set_enabled(true);
    }
}

fn source(url: String) -> RefreshSource {
    RefreshSource {
        url,
        connect: Duration::from_millis(200),
        total: Duration::from_millis(200),
        max_bytes: 1_000,
    }
}

/// The same with time for a server that is only slow.
fn patient(url: String) -> RefreshSource {
    RefreshSource {
        total: Duration::from_secs(10),
        ..source(url)
    }
}

/// A server that answers every request with `answer`.
async fn server(answer: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(answer)
        .mount(&server)
        .await;
    server
}

async fn requests(server: &MockServer) -> Vec<Request> {
    server.received_requests().await.expect("recorded")
}

/// A server that answers with `bytes` and then keeps the connection open without
/// another word. Also returns the number of its connections.
async fn stalling(bytes: Vec<u8>) -> (String, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
    let listener = listener.expect("a port");
    let url = format!("http://{}/", listener.local_addr().expect("address"));
    let connections = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&connections);
    tokio::spawn(async move {
        let mut open = Vec::new();
        while let Ok((mut stream, _)) = listener.accept().await {
            count.fetch_add(1, Ordering::SeqCst);
            let _ = stream.read(&mut [0; 4_096]).await;
            let _ = stream.write_all(&bytes).await;
            open.push(stream);
        }
    });
    (url, connections)
}

/// Waits until `done`, for 5 seconds at most.
async fn wait_until(what: &str, done: impl Fn() -> bool) {
    let since = Instant::now();
    while !done() {
        assert!(since.elapsed() < Duration::from_secs(5), "{what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// A refresh from `source` that has to fail soon and change nothing.
async fn failure(prices: &Prices, source: &RefreshSource) -> RefreshError {
    let (used, file) = (current_catalog(), std::fs::read(&prices.file).ok());
    let since = Instant::now();
    let result = refresh_once(source, &prices.file).await;
    let error = result.expect_err("no prices came");
    assert!(since.elapsed() < Duration::from_secs(2), "{error}");
    assert!(
        Arc::ptr_eq(&used, &current_catalog()),
        "{error}: the catalog in use changed"
    );
    assert_eq!(std::fs::read(&prices.file).ok(), file, "{error}: the file");
    error
}

#[tokio::test]
async fn test_a_refused_request_changes_nothing() {
    let prices = Prices::old();
    for status in [404, 500, 204] {
        let server = server(ResponseTemplate::new(status)).await;
        let error = failure(&prices, &source(server.uri())).await;
        assert!(
            matches!(&error, RefreshError::Status(s) if s.as_u16() == status),
            "{error:?}"
        );
    }
    let error = failure(&prices, &source("http://127.0.0.1:1/".to_string())).await;
    assert!(matches!(error, RefreshError::Http(_)), "{error:?}");
}

#[tokio::test]
async fn test_a_redirect_loop_ends() {
    let prices = Prices::old();
    let server = server(ResponseTemplate::new(302).insert_header("location", "/again")).await;
    let error = failure(&prices, &source(server.uri())).await;
    assert!(
        matches!(&error, RefreshError::Http(e) if e.is_redirect()),
        "{error:?}"
    );
    assert_eq!(requests(&server).await.len(), 6, "one and 5 redirects");
}

#[tokio::test]
async fn test_a_silent_server_does_not_hold_a_refresh() {
    let prices = Prices::old();
    let half = b"HTTP/1.1 200 OK\r\ncontent-length: 900\r\n\r\n{\"openai\": {".to_vec();
    for answer in [Vec::new(), half] {
        let (url, _) = stalling(answer).await;
        let error = failure(&prices, &source(url)).await;
        assert!(
            matches!(&error, RefreshError::Http(e) if e.is_timeout()),
            "{error:?}"
        );
    }
}

/// Both servers stall, so only the limit can end these downloads in time.
#[tokio::test]
async fn test_a_large_body_is_not_read_to_its_end() {
    let prices = Prices::old();
    let announced = b"HTTP/1.1 200 OK\r\ncontent-length: 1001\r\n\r\n".to_vec();
    let mut unannounced = b"HTTP/1.1 200 OK\r\n\r\n".to_vec();
    unannounced.extend([b' '; 1_001]);
    for answer in [announced, unannounced] {
        let (url, _) = stalling(answer).await;
        let error = failure(&prices, &patient(url)).await;
        assert!(matches!(error, RefreshError::TooLarge(1_000)), "{error:?}");
    }
}

#[tokio::test]
async fn test_a_useless_document_changes_nothing() {
    let prices = Prices::old();
    for body in ["{\"openai\": ", "\"s3cret\"", "[]", "{}"] {
        let server = server(ResponseTemplate::new(200).set_body_string(body)).await;
        let error = failure(&prices, &source(server.uri())).await;
        let useless = matches!(
            error,
            RefreshError::Invalid { .. } | RefreshError::Catalog(_)
        );
        assert!(useless, "{body}: {error:?}");
        assert!(!format!("{error:?}").contains("s3cret"), "{error:?}");
    }
}

#[tokio::test]
async fn test_new_prices_are_saved_and_asked_for_only_once() {
    let snapshot = Catalog::snapshot();
    let prices = Prices::without_file(snapshot);
    let server = MockServer::start().await;
    let new = ResponseTemplate::new(200)
        .insert_header("etag", "\"new\"")
        .set_body_string(document(2.0));
    Mock::given(path("/"))
        .respond_with(new)
        .expect(1)
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(header("if-none-match", "\"new\""))
        .respond_with(ResponseTemplate::new(304))
        .expect(1)
        .mount(&server)
        .await;
    let source = source(server.uri());

    let outcome = refresh_once(&source, &prices.file).await.expect("refresh");
    assert_eq!(outcome, RefreshOutcome::Updated);
    assert_eq!(price(), Some(2.0));
    let first = current_catalog();
    assert_eq!(prices.saved().as_ref(), Some(&*first));

    let outcome = refresh_once(&source, &prices.file).await.expect("refresh");
    assert_eq!(outcome, RefreshOutcome::Unchanged);
    assert_eq!(price(), Some(2.0));
    let second = current_catalog();
    assert!(second.fetched_at() > first.fetched_at(), "the date moves");
    assert_eq!(second.etag(), Some("\"new\""));
    assert_eq!(prices.saved().as_ref(), Some(&*second));

    let requests = requests(&server).await;
    assert!(!requests[0].headers.contains_key("if-none-match"));
    assert_eq!(requests[0].headers["user-agent"], "codemason");
}

/// "Not modified" means nothing when there is nothing it could refer to. The
/// `ETag` of the file does not belong to the catalog in use.
#[tokio::test]
async fn test_not_modified_needs_an_etag_of_the_catalog_in_use() {
    let prices = Prices::old();
    let server = server(ResponseTemplate::new(304)).await;
    for etag in [None, Some("dam\naged")] {
        install_catalog(catalog(3.0, hours_ago(48), etag));
        let error = failure(&prices, &source(server.uri())).await;
        assert!(matches!(error, RefreshError::Status(_)), "{error:?}");
    }
    for request in requests(&server).await {
        assert!(!request.headers.contains_key("if-none-match"));
    }
}

#[test]
fn test_next_delay() {
    assert_eq!(next_delay(None, 0), Duration::ZERO);
    assert_eq!(next_delay(Some(HOUR), 0), 23 * HOUR);
    assert_eq!(next_delay(Some(24 * HOUR), 0), Duration::ZERO);
    assert_eq!(next_delay(Some(90 * HOUR), 0), Duration::ZERO);
    for since_success in [None, Some(30 * HOUR)] {
        assert_eq!(next_delay(since_success, 1), HOUR);
        assert_eq!(next_delay(since_success, 2), HOUR);
        assert_eq!(next_delay(since_success, 3), 24 * HOUR);
        assert_eq!(next_delay(since_success, 400), 24 * HOUR);
    }
}

#[test]
fn test_the_source_is_models_dev_with_short_limits() {
    let source = RefreshSource::default();
    assert_eq!(source.url, "https://models.dev/api.json");
    assert_eq!(source.connect, Duration::from_secs(5));
    assert_eq!(source.total, Duration::from_secs(60));
    assert_eq!(source.max_bytes, 32 * 1024 * 1024);
}

#[tokio::test]
async fn test_no_request_while_switched_off() {
    let prices = Prices::old();
    price_refresh::set_enabled(false);
    let server = server(ResponseTemplate::new(200).set_body_string(document(2.0))).await;
    let task = start(source(server.uri()), prices.file.clone());
    tokio::time::sleep(Duration::from_millis(200)).await;
    task.abort();
    let error = failure(&prices, &source(server.uri())).await;
    assert!(matches!(error, RefreshError::SwitchedOff), "{error:?}");
    assert_eq!(requests(&server).await.len(), 0);
}

#[tokio::test]
async fn test_a_download_is_not_used_when_switched_off_meanwhile() {
    let prices = Prices::old();
    let slow = ResponseTemplate::new(200)
        .set_body_string(document(2.0))
        .set_delay(Duration::from_millis(300));
    let server = server(slow).await;
    let switch_off = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        price_refresh::set_enabled(false);
    };
    let source = patient(server.uri());
    let (error, ()) = tokio::join!(failure(&prices, &source), switch_off);
    assert!(matches!(error, RefreshError::SwitchedOff), "{error:?}");
    assert_eq!(requests(&server).await.len(), 1);
    assert_eq!(price(), Some(1.0));
}

/// Prices that are due: no file (the snapshot is no success of this machine), a
/// broken file, old prices, and a date in the future after the clock went back.
#[tokio::test]
async fn test_the_task_downloads_when_it_is_due() {
    let server = server(ResponseTemplate::new(200).set_body_string(document(2.0))).await;
    for case in ["no file", "broken", "old", "future"] {
        let prices = match case {
            "old" => Prices::old(),
            "future" => Prices::with(catalog(1.0, hours_ago(-24 * 365), None)),
            _ => Prices::without_file(Catalog::snapshot()),
        };
        if case == "broken" {
            std::fs::write(&prices.file, "{ broken").expect("write");
        }
        let task = start(patient(server.uri()), prices.file.clone());
        wait_until(case, || price() == Some(2.0)).await;
        task.abort();
        assert!(!last_refresh_failed());
        let age = Utc::now() - prices.saved().expect("a file").fetched_at();
        assert!(age >= TimeDelta::zero() && age < TimeDelta::minutes(1));
    }
}

/// A restart, and a refresh by another process, need no download within a day.
#[tokio::test]
async fn test_the_task_uses_a_recent_file() {
    let server = server(ResponseTemplate::new(200).set_body_string(document(2.0))).await;

    let prices = Prices::with(catalog(1.0, hours_ago(23), None));
    let task = start(source(server.uri()), prices.file.clone());
    tokio::time::sleep(Duration::from_millis(200)).await;
    task.abort();
    assert_eq!(price(), Some(1.0));
    drop(prices);

    let prices = Prices::old();
    let theirs = catalog(5.0, hours_ago(1), Some("\"theirs\""));
    prices.save(&theirs);
    let task = start(source(server.uri()), prices.file.clone());
    wait_until("their prices", || price() == Some(5.0)).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    task.abort();
    assert_eq!(*current_catalog(), theirs);
    assert_eq!(requests(&server).await.len(), 0);
}

/// Collects the log of this thread, which is also that of the refresh.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("lock").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn test_a_failure_is_one_line_in_the_log_and_not_tried_again_at_once() {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let _log = tracing::subscriber::set_default(subscriber);

    let prices = Prices::old();
    let answer = ResponseTemplate::new(200).set_body_string("\"s3cret\"");
    let server = server(answer).await;
    let task = start(patient(server.uri()), prices.file.clone());
    wait_until("a failure", last_refresh_failed).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    task.abort();

    assert_eq!(requests(&server).await.len(), 1);
    assert_eq!(price(), Some(1.0));
    let log = String::from_utf8(log.0.lock().expect("lock").clone()).expect("utf-8");
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(log.contains("WARN") && log.contains("line 1"), "{log}");
    assert!(!log.contains("s3cret"), "{log}");

    // A success ends the state.
    let good = self::server(ResponseTemplate::new(200).set_body_string(document(2.0))).await;
    let task = start(patient(good.uri()), prices.file.clone());
    wait_until("a success", || !last_refresh_failed()).await;
    task.abort();
    assert_eq!(price(), Some(2.0));
}

#[tokio::test]
async fn test_an_aborted_refresh_ends_at_once() {
    let prices = Prices::old();
    let (url, connections) = stalling(Vec::new()).await;
    let since = Instant::now();
    let task = start(patient(url), prices.file.clone());
    wait_until("a connection", || connections.load(Ordering::SeqCst) == 1).await;
    task.abort();
    assert!(task.await.expect_err("aborted").is_cancelled());
    assert!(since.elapsed() < Duration::from_secs(2));
    assert_eq!(price(), Some(1.0));
}
