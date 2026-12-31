//! `cdmn serve` refreshes the list prices in the background.
//!
//! The server under test gets a proxy of the test for https, which notes the
//! host it is asked for and hangs. So nothing reaches models.dev.

use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::Stdio;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Waits until the server on `port` answers a request.
fn wait_for_answer(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let answer = TcpStream::connect(("127.0.0.1", port)).and_then(|mut stream| {
            stream.set_read_timeout(Some(Duration::from_secs(1)))?;
            stream.write_all(b"GET /health HTTP/1.1\r\nhost: localhost\r\n\r\n")?;
            let mut start = [0; 12];
            stream.read_exact(&mut start)?;
            Ok(start)
        });
        if answer.is_ok_and(|start| start == *b"HTTP/1.1 200") {
            return;
        }
        assert!(Instant::now() < deadline, "the server does not answer");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Starts a server with the config `config` and returns the first https request
/// for the price source, if one comes within `patience` after the server answers.
/// The refresh starts before the server does.
fn asks_for_prices(config: &str, patience: Duration) -> Option<String> {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/temp/serve-prices");
    std::fs::create_dir_all(&parent).expect("scratch folder");
    let root = tempfile::tempdir_in(parent).expect("fixture folder");
    let root = root.path();
    for dir in ["home", "config/codemason", "data"] {
        std::fs::create_dir_all(root.join(dir)).expect("fixture folder");
    }
    std::fs::write(root.join("config/codemason/codemason.json"), config).expect("config file");

    let proxy = TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = format!("http://{}", proxy.local_addr().expect("address"));
    let (asked, requests) = mpsc::channel();
    std::thread::spawn(move || {
        let mut open = Vec::new();
        while let Ok((mut stream, _)) = proxy.accept() {
            let mut request = [0; 1_024];
            let length = stream.read(&mut request).unwrap_or(0);
            let request = String::from_utf8_lossy(&request[..length]).into_owned();
            if request.contains("models.dev") && asked.send(request).is_err() {
                return;
            }
            open.push(stream);
        }
    });
    // Free again for the server when this statement ends.
    let port = TcpListener::bind("127.0.0.1:0")
        .and_then(|free| free.local_addr())
        .expect("a port")
        .port();
    let server = crate::bare_cdmn::bare_cdmn(root)
        .env("HTTPS_PROXY", address)
        .args(["serve", "--addr", &format!("127.0.0.1:{port}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn cdmn serve");
    let _server = crate::test_serve_job_engine::Server(server);
    wait_for_answer(port);
    requests.recv_timeout(patience).ok()
}

#[test]
fn the_server_refreshes_prices_unless_switched_off() {
    let request = asks_for_prices("{}", Duration::from_secs(30));
    let request = request.expect("no request for prices");
    assert!(request.starts_with("CONNECT models.dev:443 "), "{request}");

    let off = r#"{"price_refresh": false}"#;
    assert_eq!(asks_for_prices(off, Duration::from_secs(1)), None);
}
