//! `cdmn serve` refreshes the list prices in the background.
//!
//! The server under test gets a proxy of the test for https, which notes the
//! host it is asked for and hangs. So nothing reaches models.dev.

use std::io::Read as _;
use std::net::TcpListener;
use std::path::Path;
use std::process::Stdio;
use std::sync::mpsc;
use std::time::Duration;

/// Starts a server with the config `config` and returns the first https request
/// for the price source, if one comes within `patience`.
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
    let server = crate::bare_cdmn::bare_cdmn(root)
        .env("HTTPS_PROXY", address)
        .args(["serve", "--addr", "127.0.0.1:0"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn cdmn serve");
    let _server = crate::test_serve_job_engine::Server(server);
    requests.recv_timeout(patience).ok()
}

#[test]
fn the_server_refreshes_prices_unless_switched_off() {
    let request = asks_for_prices("{}", Duration::from_secs(30));
    let request = request.expect("no request for prices");
    assert!(request.starts_with("CONNECT models.dev:443 "), "{request}");

    let off = r#"{"price_refresh": false}"#;
    assert_eq!(asks_for_prices(off, Duration::from_secs(3)), None);
}
