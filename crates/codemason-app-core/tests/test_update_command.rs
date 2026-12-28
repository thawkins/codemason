//! `/update` and `/update install` against a release server of the test: no
//! request leaves the machine and only a file of the test is replaced.
//!
//! `clippy::await_holding_lock` is allowed because the release server is a
//! setting of the process, so each test holds the lock until it ends.

#![allow(clippy::await_holding_lock)]

use std::path::PathBuf;

use axum::{Router, http::StatusCode, routing::get};
use codemason_agent::event::Event;
use codemason_agent::updater::{release_asset_name, set_update_source};

mod support;

const TAG: &str = "v999.0.0";
const NEW_BINARY: &str = "the new binary";
/// The SHA-256 of [`NEW_BINARY`].
const NEW_DIGEST: &str = "sha256:64569ce4b96d24bada72047740c74f584e2c7350f231713695f162b8821db5fd";
const NOTES: &str = "The notes of a release are longer than a status line, and the hint on how to \
                     install it comes after them, so nothing of the report may be cut off.";

/// A release server; `digest` is the one it publishes for the binary.
pub async fn release_server(tag: &str, status: StatusCode, digest: &str) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("address"));
    let name = release_asset_name(tag, std::env::consts::OS, std::env::consts::ARCH);
    let release = serde_json::json!({
        "tag_name": tag,
        "body": NOTES,
        "assets": [{
            "name": name.expect("releases have a binary for this platform"),
            "browser_download_url": format!("{base}/binary"),
            "digest": digest,
        }],
    });
    let router = Router::new()
        .route(
            "/latest",
            get(move || async move { (status, release.to_string()) }),
        )
        .route("/binary", get(|| async { NEW_BINARY }));
    tokio::spawn(async move { axum::serve(listener, router).await });
    format!("{base}/latest")
}

/// Runs `command` with the updates of `url`. Returns what it reports and the
/// content of the binary afterwards.
async fn run(command: &str, url: &str) -> (String, String) {
    let temp = crate::test_temp_dir().expect("tempdir");
    let binary: PathBuf = temp.path().join("cdmn");
    std::fs::write(&binary, "the old binary").expect("binary");
    set_update_source(url, &binary);

    let mut app = support::make_app();
    app.session.session_id = Some("s1".to_string());
    app.session.is_processing = true;
    let mut events = app.event_bus.subscribe();
    app.execute_slash_command(command).await;
    let report = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            let event = events.recv().await.expect("event");
            if let Event::AgentNotice { message, .. } = &event {
                let message = message.clone();
                app.handle_event(event).await;
                return message;
            }
        }
    })
    .await
    .expect("a report");
    let shown = app.session.messages.last().expect("a message");
    assert!(shown.text_content().contains(&report), "all of it is shown");
    assert!(app.session.is_processing, "the answer that runs goes on");
    let files = std::fs::read_dir(temp.path()).expect("folder").count();
    assert_eq!(files, 1, "no download is left behind");
    (report, std::fs::read_to_string(&binary).expect("binary"))
}

#[tokio::test]
async fn test_update_install_replaces_the_binary_with_the_verified_release() {
    let _guard = crate::global_env_lock();
    let url = release_server(TAG, StatusCode::OK, NEW_DIGEST).await;
    let (report, binary) = Box::pin(run("/update install", &url)).await;
    assert!(report.contains("Updated to v999.0.0"), "{report}");
    assert_eq!(binary, NEW_BINARY);
}

#[tokio::test]
async fn test_update_install_keeps_the_binary_when_the_digest_differs() {
    let _guard = crate::global_env_lock();
    let url = release_server(TAG, StatusCode::OK, &format!("sha256:{}", "0".repeat(64))).await;
    let (report, binary) = Box::pin(run("/update install", &url)).await;
    assert!(report.contains("SHA-256 verification"), "{report}");
    assert_eq!(binary, "the old binary");
}

#[tokio::test]
async fn test_update_check_reports_the_newer_release_and_installs_nothing() {
    let _guard = crate::global_env_lock();
    let url = release_server(TAG, StatusCode::OK, NEW_DIGEST).await;
    let (report, binary) = Box::pin(run("/update", &url)).await;
    assert!(
        report.contains("Update available: **v999.0.0**"),
        "{report}"
    );
    assert!(report.contains(NOTES), "{report}");
    assert!(report.contains("/update install"), "{report}");
    assert_eq!(binary, "the old binary");
}

/// A check that failed knows nothing about the version.
#[tokio::test]
async fn test_update_says_that_the_check_failed() {
    let _guard = crate::global_env_lock();
    let url = release_server(TAG, StatusCode::FORBIDDEN, NEW_DIGEST).await;
    for command in ["/update", "/update install"] {
        let (report, binary) = Box::pin(run(command, &url)).await;
        assert!(report.contains("Could not check for updates"), "{report}");
        assert!(report.contains("403"), "{report}");
        assert!(!report.contains("up to date"), "{report}");
        assert_eq!(binary, "the old binary");
    }
}
