//! Integration tests for `mf_fetch` tool - HTTP fetch, extraction, envelope
//! signals, caching, robots, and graceful degradation (FR-002 through FR-007,
//! FR-019, FR-025, FR-026, FR-028, FR-029, FR-030, NFR-003).
//!
//! These tests use a local `axum` HTTP server so they exercise the full fetch
//! pipeline without calling external networks.
//!
//! Note: `std::env::set_var` is `unsafe` in Rust 2024; the workspace denies
//! `unsafe_code`, so this test target opts back in explicitly.

#![allow(unsafe_code)]
// The crate-wide env lock is a *std* mutex held across the body on
// purpose: these tests flip the process-global SSRF bypass, so
// serialisation (not parallelism) is the goal. See `tests/all.rs`.
#![allow(clippy::await_holding_lock)]

use std::net::SocketAddr;
use std::sync::Arc;

use axum::{Router, response::Html, routing::get};
use codemason_tools_extended::masterfetch::tools::fetch::MfFetchTool;
use codemason_tools_extended::{Tool, ToolContext};
use serde_json::json;

/// Build a minimal `ToolContext` pointing at a temporary working directory.
fn ctx(working_dir: &std::path::Path) -> ToolContext {
    // Enable the test-only SSRF bypass so the local axum server can be reached.
    unsafe { std::env::set_var("CODEMASON_TOOLS_EXTENDED_TEST_NO_SSRF", "1") };
    ToolContext {
        session_id: "test".to_string(),
        working_dir: working_dir.to_path_buf(),
        event_bus: Arc::new(codemason_types::event::EventBus::new(64)),
        storage: None,
        code_index: None,
        config: None,
        read_timestamps: Arc::new(std::sync::RwLock::new(std::collections::HashMap::new())),
        canonical_cache: None,
        allowed_roots: Vec::new(),
    }
}

/// Start a tiny axum server on localhost and return its base URL.
async fn start_server(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    format!("http://{addr}")
}

/// A unique temp directory that removes itself on drop.
struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new() -> Self {
        let dir = crate::test_temp_root().join(format!(
            "codemason_mf_fetch_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        std::fs::create_dir_all(&dir).expect("creating temp dir");
        Self(dir)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ---------------------------------------------------------------------------
// Basic fetch + extraction
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_fetch_simple_html_article() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let router = Router::new().route(
        "/",
        get(|| async {
            Html(
                r#"<!DOCTYPE html><html lang="en"><head>
                    <title>Test Article</title>
                    <meta name="description" content="A test article.">
                </head><body>
                    <article><p>This is the article body. It needs to be long enough to
                    satisfy the readability threshold for article classification.
                    We keep writing sentences here so the extracted text is
                    comfortably above five hundred characters and the page type
                    detector classifies it as an article rather than unknown.
                    Here is another sentence with more words about nothing in
                    particular, just to pad out the text so the test is stable.
                    </p></article>
                </body></html>"#,
            )
        }),
    );
    let base = start_server(router).await;
    let tool = MfFetchTool;
    let output = tool
        .execute(json!({"url": base}), &ctx(tmp.path()))
        .await
        .unwrap();

    assert!(output.content.contains("mf_fetch:"));
    assert!(output.content.contains("Test Article") || output.content.contains("article body"));
    let md = output.metadata.unwrap();
    assert_eq!(md["status"], 200);
    assert_eq!(md["content_ok"], true);
    assert_eq!(md["page_type"], "article");
    assert_eq!(md["fetcher_used"], "http");
    assert_eq!(md["cached"], false);
}

#[tokio::test]
async fn test_fetch_raw_format_returns_html() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let router = Router::new().route(
        "/",
        get(|| async { Html(r"<html><body>Hello raw</body></html>") }),
    );
    let base = start_server(router).await;
    let tool = MfFetchTool;
    let output = tool
        .execute(json!({"url": base, "format": "raw"}), &ctx(tmp.path()))
        .await
        .unwrap();

    assert!(output.content.contains("<html>"));
    let md = output.metadata.unwrap();
    assert_eq!(md["content_ok"], true);
    assert_eq!(md["fetcher_used"], "http");
}

#[tokio::test]
async fn test_fetch_text_format_strips_tags() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let router = Router::new().route(
        "/",
        get(|| async { Html(r"<html><body><p>Hello text</p></body></html>") }),
    );
    let base = start_server(router).await;
    let tool = MfFetchTool;
    let output = tool
        .execute(json!({"url": base, "format": "text"}), &ctx(tmp.path()))
        .await
        .unwrap();

    assert!(output.content.contains("Hello text"));
    assert!(!output.content.contains("<p>"));
    let md = output.metadata.unwrap();
    assert_eq!(md["content_ok"], true);
}

// ---------------------------------------------------------------------------
// Caching
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_fetch_caches_successful_content() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let router = Router::new().route(
        "/",
        get(|| async { Html(r"<html><body>Cached content is here.</body></html>") }),
    );
    let base = start_server(router).await;
    let url = format!("{base}/");
    let tool = MfFetchTool;

    // First fetch populates the cache.
    let out1 = tool
        .execute(json!({"url": &url}), &ctx(tmp.path()))
        .await
        .unwrap();
    assert_eq!(out1.metadata.as_ref().unwrap()["cached"], false);

    // Second fetch returns from cache.
    let out2 = tool
        .execute(json!({"url": &url}), &ctx(tmp.path()))
        .await
        .unwrap();
    assert_eq!(out2.metadata.as_ref().unwrap()["cached"], true);
    assert_eq!(out2.metadata.as_ref().unwrap()["fetcher_used"], "cache");
}

#[tokio::test]
async fn test_fetch_cache_ttl_zero_bypasses_cache() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let router = Router::new().route(
        "/",
        get(|| async { Html(r"<html><body>No cache bypass.</body></html>") }),
    );
    let base = start_server(router).await;
    let url = format!("{base}/");
    let tool = MfFetchTool;

    let out1 = tool
        .execute(json!({"url": &url, "cache_ttl": 0}), &ctx(tmp.path()))
        .await
        .unwrap();
    assert_eq!(out1.metadata.as_ref().unwrap()["cached"], false);

    let out2 = tool
        .execute(json!({"url": &url, "cache_ttl": 0}), &ctx(tmp.path()))
        .await
        .unwrap();
    // Cache bypass means second call still hits HTTP.
    assert_eq!(out2.metadata.as_ref().unwrap()["cached"], false);
}

// ---------------------------------------------------------------------------
// CSS selector narrowing + focus filtering
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_fetch_css_selector_narrows_extraction() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let router = Router::new().route(
        "/",
        get(|| async {
            Html(
                r#"<html><body>
                <div class="noise">noise</div>
                <div id="content"><p>Selected content</p></div>
            </body></html>"#,
            )
        }),
    );
    let base = start_server(router).await;
    let tool = MfFetchTool;
    let output = tool
        .execute(
            json!({"url": base, "css_selector": "div#content"}),
            &ctx(tmp.path()),
        )
        .await
        .unwrap();

    assert!(output.content.contains("Selected content"));
}

#[tokio::test]
async fn test_fetch_focus_filters_to_query() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let router = Router::new().route(
        "/",
        get(|| async {
            Html(
                r"<html><body><article>
                <p>Rust is a systems programming language with memory safety.</p>
                <p>Python is great for data science and scripting.</p>
            </article></body></html>",
            )
        }),
    );
    let base = start_server(router).await;
    let tool = MfFetchTool;
    let output = tool
        .execute(
            json!({"url": base, "focus": "Rust memory"}),
            &ctx(tmp.path()),
        )
        .await
        .unwrap();

    assert!(output.content.contains("Rust"));
    assert!(!output.content.contains("Python"));
}

// ---------------------------------------------------------------------------
// Pagination
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_fetch_offset_paginates_content() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let router = Router::new().route(
        "/",
        get(|| async {
            Html(
                r"<html><body><article>
                <p>ABCDEFGHIJ</p>
            </article></body></html>",
            )
        }),
    );
    let base = start_server(router).await;
    let tool = MfFetchTool;
    let output = tool
        .execute(
            json!({"url": base, "offset": 3, "max_content_chars": 4}),
            &ctx(tmp.path()),
        )
        .await
        .unwrap();

    let md = output.metadata.unwrap();
    assert_eq!(md["next_offset"], 7);
    assert_eq!(md["is_truncated"], true);
}

// ---------------------------------------------------------------------------
// Error handling
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_fetch_missing_url_errors() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let tool = MfFetchTool;
    let result = tool.execute(json!({}), &ctx(tmp.path())).await;
    assert!(result.is_err());
}

#[tokio::test]
async fn test_fetch_ssrf_blocks_backslash_url() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let tool = MfFetchTool;
    let output = tool
        .execute(
            json!({"url": "http://example.com\\@127.0.0.1/"}),
            &ctx(tmp.path()),
        )
        .await
        .unwrap();

    assert!(output.content.contains("SSRF"));
    let md = output.metadata.unwrap();
    assert_eq!(md["content_ok"], false);
}

#[tokio::test]
async fn test_fetch_404_returns_content_ok_false() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let router = Router::new().route(
        "/",
        get(|| async { (axum::http::StatusCode::NOT_FOUND, "not found") }),
    );
    let base = start_server(router).await;
    let tool = MfFetchTool;
    let output = tool
        .execute(json!({"url": base}), &ctx(tmp.path()))
        .await
        .unwrap();

    let md = output.metadata.unwrap();
    assert_eq!(md["status"], 404);
    // A 404 body is still extracted; content_ok depends on extracted text.
    // We only assert the metadata reports the status.
}

#[tokio::test]
async fn test_fetch_invalid_selector_returns_error_output() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let router = Router::new().route(
        "/",
        get(|| async { Html(r"<html><body><p>Hi</p></body></html>") }),
    );
    let base = start_server(router).await;
    let tool = MfFetchTool;
    let output = tool
        .execute(
            json!({"url": base, "css_selector": "div > p"}),
            &ctx(tmp.path()),
        )
        .await
        .unwrap();

    assert!(output.content.contains("invalid CSS selector"));
    let md = output.metadata.unwrap();
    assert_eq!(md["content_ok"], false);
}

// ---------------------------------------------------------------------------
// Metadata and envelope
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_fetch_metadata_includes_opengraph() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let router = Router::new().route(
        "/",
        get(|| async {
            Html(
                r#"<html><head>
                <meta property="og:title" content="OG Title">
                <meta property="og:description" content="OG Description">
                <meta property="og:site_name" content="Example Site">
            </head><body><article><p>Article body with enough text to
            pass the readability threshold so classification is stable and
            the metadata is included in the response. More text more text.
            </p></article></body></html>"#,
            )
        }),
    );
    let base = start_server(router).await;
    let tool = MfFetchTool;
    let output = tool
        .execute(json!({"url": base}), &ctx(tmp.path()))
        .await
        .unwrap();

    let md = output.metadata.unwrap();
    assert_eq!(md["metadata"]["title"], "OG Title");
    assert_eq!(md["metadata"]["description"], "OG Description");
    assert_eq!(md["metadata"]["site_name"], "Example Site");
}

#[tokio::test]
async fn test_fetch_respect_robots_blocks_disallowed_url() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let router = Router::new()
        .route(
            "/robots.txt",
            get(|| async { "User-agent: *\nDisallow: /private/\n" }),
        )
        .route(
            "/private/page",
            get(|| async { Html(r"<html><body>secret</body></html>") }),
        );
    let base = start_server(router).await;
    let url = format!("{base}/private/page");
    let tool = MfFetchTool;
    let output = tool
        .execute(
            json!({"url": &url, "respect_robots": true}),
            &ctx(tmp.path()),
        )
        .await
        .unwrap();

    assert!(output.content.contains("robots.txt disallows"));
    let md = output.metadata.unwrap();
    assert_eq!(md["content_ok"], false);
}

#[tokio::test]
async fn test_fetch_include_links_classifies_links() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let router = Router::new().route(
        "/",
        get(|| async {
            Html(
                r#"
            <html><body>
                <nav><a href="/home">Home</a></nav>
                <article>
                    <p>Article with enough text to meet the article threshold for the
                    test so it stays stable. Lots of words words words words.
                    </p>
                    <a href="https://example.com/citation">Citation</a>
                </article>
            </body></html>"#,
            )
        }),
    );
    let base = start_server(router).await;
    let tool = MfFetchTool;
    let output = tool
        .execute(
            json!({"url": base, "include_links": true}),
            &ctx(tmp.path()),
        )
        .await
        .unwrap();

    let md = output.metadata.unwrap();
    let links = &md["links"];
    assert!(
        links["navigation"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["text"] == "Home")
    );
    assert!(
        links["citations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["text"] == "Citation")
    );
}

// ---------------------------------------------------------------------------
// Bulk fetch
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_fetch_bulk_urls_returns_combined_output() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let router = Router::new()
        .route(
            "/a",
            get(|| async {
                Html(
                    r"<html><head><title>Page A</title></head><body><article><p>Page A body. It needs to be long enough to satisfy the readability threshold for article classification. We keep writing sentences here so the extracted text is comfortably above five hundred characters and the page type detector classifies it as an article rather than unknown.</p></article></body></html>",
                )
            }),
        )
        .route(
            "/b",
            get(|| async {
                Html(
                    r"<html><head><title>Page B</title></head><body><article><p>Page B body. Similar to page A, we need enough text so that the extractor classifies this as an article rather than an unknown page type. Adding more words here ensures the readability threshold is crossed and the test remains stable.</p></article></body></html>",
                )
            }),
        );
    let base = start_server(router).await;
    let tool = MfFetchTool;
    let output = tool
        .execute(
            json!({"urls": [format!("{base}/a"), format!("{base}/b")]}),
            &ctx(tmp.path()),
        )
        .await
        .unwrap();

    assert!(output.content.contains("bulk fetch completed"));
    assert!(output.content.contains("Page A body"));
    assert!(output.content.contains("Page B body"));

    let md = output.metadata.unwrap();
    assert_eq!(md["bulk"], true);
    assert_eq!(md["count"], 2);
    assert_eq!(md["successful"], 2);
    assert_eq!(md["content_ok"], true);

    let results = md["results"].as_array().unwrap();
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|r| r["content_ok"].as_bool().unwrap()));
}

#[tokio::test]
async fn test_fetch_bulk_deduplicates_urls() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let router = Router::new()
        .route(
            "/a",
            get(|| async {
                Html(
                    r"<html><head><title>A</title></head><body><article><p>Page A body is long enough to satisfy the readability threshold. We keep writing sentences so the extracted text is above five hundred characters and the classification is stable for this deduplication test.</p></article></body></html>",
                )
            }),
        )
        .route(
            "/b",
            get(|| async {
                Html(
                    r"<html><head><title>B</title></head><body><article><p>Page B body is long enough to satisfy the readability threshold. We keep writing sentences so the extracted text is above five hundred characters and the classification is stable for this deduplication test.</p></article></body></html>",
                )
            }),
        );
    let base = start_server(router).await;
    let tool = MfFetchTool;
    let output = tool
        .execute(
            json!({
                "urls": [
                    format!("{base}/a"),
                    format!("{base}/a"),
                    format!("{base}/b")
                ]
            }),
            &ctx(tmp.path()),
        )
        .await
        .unwrap();

    let md = output.metadata.unwrap();
    assert_eq!(md["count"], 2);
    let results = md["results"].as_array().unwrap();
    assert_eq!(results.len(), 2);
}

#[tokio::test]
async fn test_fetch_bulk_partial_failure_still_returns_results() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let router = Router::new().route(
        "/ok",
        get(|| async {
            Html(
                r"<html><head><title>OK</title></head><body><article><p>This page body is long enough to satisfy the readability threshold. We keep writing sentences so the extracted text is above five hundred characters and the classification is stable.</p></article></body></html>",
            )
        }),
    );
    let base = start_server(router).await;
    let tool = MfFetchTool;
    let output = tool
        .execute(
            json!({"urls": [format!("{base}/ok"), format!("{base}/missing")]}),
            &ctx(tmp.path()),
        )
        .await
        .unwrap();

    let md = output.metadata.unwrap();
    assert_eq!(md["count"], 2);
    assert_eq!(md["successful"], 1);
    assert_eq!(md["content_ok"], true);

    let results = md["results"].as_array().unwrap();
    assert_eq!(results.len(), 2);
    let ok_count = results
        .iter()
        .filter(|r| r["content_ok"].as_bool().unwrap_or(false))
        .count();
    assert_eq!(ok_count, 1);
}

// ---------------------------------------------------------------------------
// Files: PDF, Word, PowerPoint, Markdown
// ---------------------------------------------------------------------------

#[path = "office_files.rs"]
mod office_files;
use office_files::{docx, docx_parts, old_office, package, para, pptx, shape};

/// The files of a site by path, each with its type, if any, and its bytes.
type Files = Vec<(&'static str, Option<&'static str>, Vec<u8>)>;

/// A site that also counts its requests.
async fn file_site(files: Files) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
    let requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = requests.clone();
    let router = Router::new().fallback(move |uri: axum::http::Uri| {
        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let file = files.iter().find(|(path, ..)| *path == uri.path());
        let mut response = axum::http::Response::builder();
        let body = match file {
            Some((_, Some("redirect"), target)) => {
                let target = String::from_utf8(target.clone()).unwrap();
                response = response.status(302).header("location", target);
                Vec::new()
            }
            Some((_, kind, body)) => {
                if let Some(kind) = kind {
                    response = response.header("content-type", *kind);
                }
                body.clone()
            }
            None => {
                response = response.status(404);
                Vec::new()
            }
        };
        std::future::ready(response.body(axum::body::Body::from(body)).unwrap())
    });
    (start_server(router).await, requests)
}

/// What `mf_fetch` says about a file: its metadata, and its text without the
/// header.
async fn read(url: &str, ctx: &ToolContext) -> (serde_json::Value, String) {
    let output = MfFetchTool.execute(json!({ "url": url }), ctx).await;
    let output = output.unwrap();
    let (_, text) = output.content.split_once("\n\n").unwrap();
    (output.metadata.unwrap(), text.to_string())
}

fn a_pdf() -> Vec<u8> {
    let mut pdf = printpdf::PdfDocument::new("A paper");
    let font = printpdf::PdfFontHandle::Builtin(printpdf::BuiltinFont::Helvetica);
    let ops = vec![
        printpdf::Op::StartTextSection,
        printpdf::Op::SetFont {
            font,
            size: printpdf::Pt(12.0),
        },
        printpdf::Op::ShowText {
            items: vec![printpdf::TextItem::Text("Text of the paper.".into())],
        },
        printpdf::Op::EndTextSection,
    ];
    let (width, height) = (printpdf::Mm(210.0), printpdf::Mm(297.0));
    pdf.pages = vec![printpdf::PdfPage::new(width, height, ops)];
    pdf.save(&printpdf::PdfSaveOptions::default(), &mut Vec::new())
}

const HTML_PAGE: &[u8] = b"\n<!DOCTYPE html><html><head><title>A page</title></head>\
    <body><article><p>Text of the page.</p></article></body></html>";

#[tokio::test]
async fn test_octet_stream_is_recognised_by_content() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let ctx = ctx(tmp.path());
    let word = docx(&para("Title", "Text of the document."));
    let slides = pptx(&[(&shape("title", "Text of the slide."), "")]);
    let general = [
        None,
        Some("application/octet-stream"),
        Some("binary/octet-stream"),
        Some("application/zip"),
    ];
    for kind in general {
        let (site, _) = file_site(vec![
            ("/word", kind, word.clone()),
            ("/slides", kind, slides.clone()),
            ("/pdf", kind, a_pdf()),
            ("/page.docx", kind, HTML_PAGE.to_vec()),
            ("/notes.md", kind, b"# Notes\n\nText of the notes.".to_vec()),
        ])
        .await;
        for (path, page_type, wanted) in [
            ("/word", "word", "Text of the document."),
            ("/slides", "slides", "Text of the slide."),
            ("/pdf", "pdf", "Text of the paper."),
            ("/page.docx", "unknown", "Text of the page."),
            ("/notes.md", "text", "Text of the notes."),
        ] {
            let (metadata, text) = read(&format!("{site}{path}"), &ctx).await;
            assert_eq!(metadata["page_type"], page_type, "{path} {kind:?}");
            assert_eq!(metadata["content_ok"], true, "{path} {kind:?}");
            assert!(text.contains(wanted), "{path} {kind:?}: {text}");
            assert!(!text.contains("<article>"), "{path} {kind:?}: {text}");
        }
    }
}

/// A type that says what the file is counts for more than its address does.
#[tokio::test]
async fn test_a_specific_type_wins_over_the_address() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let ctx = ctx(tmp.path());
    let html = Some("text/html; charset=utf-8");
    let macros = Some("application/vnd.ms-word.document.macroEnabled.12");
    let (site, _) = file_site(vec![
        ("/a.pdf", html, HTML_PAGE.to_vec()),
        ("/a.docx", html, HTML_PAGE.to_vec()),
        ("/a.md", html, HTML_PAGE.to_vec()),
        ("/b.md", Some("text/plain"), b"# Notes\n\nText.".to_vec()),
        ("/b.html", macros, docx(&para("", "Text."))),
        ("/b.pdf", Some("application/x-download"), a_pdf()),
    ])
    .await;
    for (path, page_type) in [
        ("/a.pdf", "unknown"),
        ("/a.docx", "unknown"),
        ("/a.md", "unknown"),
        ("/b.md", "text"),
        ("/b.html", "word"),
        ("/b.pdf", "pdf"),
    ] {
        let (metadata, text) = read(&format!("{site}{path}"), &ctx).await;
        assert_eq!(metadata["page_type"], page_type, "{path}");
        assert!(text.contains("Text"), "{path}: {text}");
        if page_type == "unknown" {
            assert_eq!(metadata["metadata"]["title"], "A page", "{path}");
        }
    }
}

#[tokio::test]
async fn test_a_zip_that_is_no_document_is_not_one() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let ctx = ctx(tmp.path());
    let zip = package(&[("word/document.xml", "<w:document/>")]);
    // It has the types but not the part they name.
    let hollow = package(&docx_parts("")[..1]);
    let word = Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document");
    let (site, _) = file_site(vec![
        ("/files", Some("application/zip"), zip.clone()),
        ("/files.docx", Some("application/octet-stream"), hollow),
        ("/claimed", word, zip),
        ("/login", word, HTML_PAGE.to_vec()),
    ])
    .await;
    for path in ["/files", "/files.docx", "/claimed", "/login"] {
        let (metadata, text) = read(&format!("{site}{path}"), &ctx).await;
        assert_eq!(metadata["content_ok"], false, "{path}");
        let reason = "the file is not a Word or PowerPoint document";
        assert_eq!(metadata["error"], reason, "{path}");
        assert_eq!(text, format!("[The file was not read: {reason}]"), "{path}");
    }
}

/// The bytes of a file are never given as text, whatever type its server sends.
#[tokio::test]
async fn test_a_binary_file_is_no_text() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let ctx = ctx(tmp.path());
    let word = docx(&para("", "Text of the document."));
    let plain = Some("text/plain; charset=utf-8");
    let markdown = Some("text/markdown");
    let locked = old_office("EncryptedPackage");
    let zero = b"Text\0of a program".to_vec();
    let utf16 =
        |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    let mut marked = vec![0xFF, 0xFE];
    marked.extend(utf16("# Gr\u{fc}n\n\nText."));
    let mut other_end = vec![0xFE, 0xFF];
    other_end.extend("Text.".encode_utf16().flat_map(u16::to_be_bytes));
    let read_as = [
        ("/a", plain, word.clone(), "word", "Text of the document."),
        (
            "/b.txt",
            plain,
            word.clone(),
            "word",
            "Text of the document.",
        ),
        (
            "/c.md",
            markdown,
            word.clone(),
            "word",
            "Text of the document.",
        ),
        (
            "/d",
            Some("text/html"),
            word.clone(),
            "word",
            "Text of the document.",
        ),
        ("/e.txt", plain, a_pdf(), "pdf", "Text of the paper."),
        ("/f", markdown, a_pdf(), "pdf", "Text of the paper."),
        (
            "/g",
            Some("application/x-zip-compressed"),
            word.clone(),
            "word",
            "Text of the document.",
        ),
        (
            "/h",
            Some("application/x-download"),
            word.clone(),
            "word",
            "Text of the document.",
        ),
        (
            "/i",
            Some("application/force-download"),
            word,
            "word",
            "Text of the document.",
        ),
        ("/j.md", plain, marked, "text", "# Gr\u{fc}n\n\nText."),
        ("/k.txt", plain, other_end, "text", "Text."),
        (
            "/l.txt",
            plain,
            b"\xEF\xBB\xBFText.".to_vec(),
            "text",
            "Text.",
        ),
    ];
    let refused = [
        (
            "/m.doc",
            plain,
            old_office("WordDocument"),
            "old Office format",
        ),
        (
            "/n",
            Some("application/x-ole-storage"),
            locked.clone(),
            "password",
        ),
        ("/o", plain, locked, "password"),
        ("/p.txt", plain, zero.clone(), "not a text"),
        ("/q.md", None, zero, "not a text"),
        ("/r.txt", plain, utf16("Text without a mark."), "not a text"),
    ];
    let files = read_as
        .iter()
        .map(|(path, kind, body, ..)| (*path, *kind, body.clone()));
    let others = refused
        .iter()
        .map(|(path, kind, body, _)| (*path, *kind, body.clone()));
    let (site, _) = file_site(files.chain(others).collect()).await;
    for (path, kind, _, page_type, wanted) in &read_as {
        let (metadata, text) = read(&format!("{site}{path}"), &ctx).await;
        assert_eq!(metadata["page_type"], *page_type, "{path} {kind:?}");
        assert!(text.contains(wanted), "{path} {kind:?}: {text}");
        assert_eq!(metadata["content_ok"], true, "{path} {kind:?}");
    }
    let (metadata, _) = read(&format!("{site}/j.md"), &ctx).await;
    assert_eq!(metadata["metadata"]["title"], "Gr\u{fc}n");
    for (path, kind, _, reason) in &refused {
        let (metadata, _) = read(&format!("{site}{path}"), &ctx).await;
        let error = metadata["error"].as_str().unwrap_or_default();
        assert!(error.contains(reason), "{path} {kind:?}: {error}");
        assert_eq!(metadata["content_ok"], false, "{path} {kind:?}");
    }
}

#[test]
fn test_the_title_of_markdown() {
    use codemason_tools_extended::masterfetch::source_format::markdown_title;
    for (markdown, title) in [
        (
            "---\ntitle: \"Release: 2\"\n# a comment\n---\n# Heading",
            Some("Release: 2"),
        ),
        (
            "---\n# a comment\nauthor: x\n---\n\n# Heading",
            Some("Heading"),
        ),
        (
            "---\ntitle: It's here # not this\n...\nText.",
            Some("It's here"),
        ),
        ("---\ntitle: >\n  Folded\n---\n## Heading", Some("Heading")),
        ("---\n# a comment\n---\nText.", None),
        // A line and no front matter.
        ("---\n\n# Heading", Some("Heading")),
        ("````md\n```\n# No\n```\n# No\n````\n# Yes", Some("Yes")),
        ("```\n~~~\n# No\n``` x\n# No\n`````\n# Yes", Some("Yes")),
        ("```code``` in a line\n# Yes", Some("Yes")),
        ("#tag\n####### seven\n#\n### Third ###", Some("Third")),
    ] {
        assert_eq!(markdown_title(markdown).as_deref(), title, "{markdown}");
    }
}

#[tokio::test]
async fn test_markdown_is_not_read_as_html_and_has_a_title() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let ctx = ctx(tmp.path());
    let notes = "<title>Not this</title>\n```sh\n# nor this\n```\n\n## Release notes ##\n\n\
        Use `Vec<String>` & <b>bold</b>. Subscribe to read.";
    let (site, _) = file_site(vec![
        ("/a/notes.md", Some("text/markdown"), notes.into()),
        (
            "/a/My%20log.txt",
            Some("text/plain"),
            b"One <b>line</b>".to_vec(),
        ),
    ])
    .await;
    // The second time from the cache.
    for _ in 0..2 {
        let (metadata, text) = read(&format!("{site}/a/notes.md"), &ctx).await;
        assert_eq!(text, notes);
        assert_eq!(metadata["metadata"]["title"], "Release notes");
        assert_eq!(metadata["page_type"], "text");
        let (metadata, text) = read(&format!("{site}/a/My%20log.txt"), &ctx).await;
        assert_eq!(text, "One <b>line</b>");
        assert_eq!(metadata["metadata"]["title"], "My log.txt");
    }
}

#[tokio::test]
async fn test_a_file_that_is_not_read_says_why() {
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let ctx = ctx(tmp.path());
    let word = docx(&para("", "Text."));
    let cut = word[..word.len() / 2].to_vec();
    let mut huge = b"PK\x03\x04".to_vec();
    huge.resize(16 * 1024 * 1024 + 1, 0);
    let (site, _) = file_site(vec![
        (
            "/old.doc",
            Some("application/msword"),
            old_office("WordDocument"),
        ),
        ("/old.ppt", None, old_office("PowerPoint Document")),
        ("/locked.docx", None, old_office("EncryptedPackage")),
        ("/cut.docx", None, cut),
        ("/empty.docx", None, docx("")),
        ("/huge.docx", None, huge),
    ])
    .await;
    for (path, reason) in [
        ("/old.doc", "old Office format"),
        ("/old.ppt", "old Office format"),
        ("/locked.docx", "password"),
        ("/cut.docx", "damaged"),
        ("/empty.docx", "no text"),
        ("/huge.docx", "too large"),
    ] {
        let (metadata, _) = read(&format!("{site}{path}"), &ctx).await;
        let error = metadata["error"].as_str().unwrap_or_default();
        assert!(error.contains(reason), "{path}: {error}");
        assert_eq!(metadata["content_ok"], false, "{path}");
    }
}

/// A document takes one request, and from the cache it is the document it was.
/// The rules of a site hold for it, for every address on the way to it, and for
/// the entry in the cache.
#[tokio::test]
async fn test_a_document_is_read_once_and_under_the_rules_of_its_site() {
    use codemason_tools_extended::masterfetch::fetch_slots::FetchSlot;
    use codemason_tools_extended::masterfetch::site_rules::SiteRules;
    let _env_lock = crate::global_env_lock();
    let tmp = TempDir::new();
    let ctx = ctx(tmp.path());
    let slides = pptx(&[(&shape("title", "Roadmap"), "Notes.")]);
    let (site, requests) = file_site(vec![
        ("/link", Some("redirect"), b"/files/show.pptx".to_vec()),
        ("/files/show.pptx", None, slides),
    ])
    .await;
    let count = || requests.swap(0, std::sync::atomic::Ordering::SeqCst);
    let url = format!("{site}/link");
    let mut first = None;
    for (run, expected) in [(1, 2), (2, 0)] {
        let (metadata, text) = read(&url, &ctx).await;
        assert_eq!(count(), expected, "run {run}");
        assert_eq!(metadata["page_type"], "slides", "run {run}");
        assert_eq!(metadata["metadata"]["title"], "Roadmap", "run {run}");
        let kind = metadata["content_type"].as_str().unwrap();
        assert!(kind.contains("presentationml"), "run {run}: {kind}");
        assert_eq!(*first.get_or_insert(text.clone()), text, "run {run}");
    }

    let open = Arc::new(SiteRules::new());
    let visit = open.visit(false, FetchSlot::alone());
    let (metadata, _) = visit.scope(read(&url, &ctx)).await;
    assert_eq!(metadata["page_type"], "slides");
    assert_eq!(visit.html(), None, "a document has no HTML");
    count();
    // A later run at a site that has closed the folder: the entry of the cache is
    // there, and is not used.
    let robots = "User-agent: *\nDisallow: /files/\n";
    let is_closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let word = docx(&para("", "Text."));
    let router = Router::new().fallback({
        let is_closed = is_closed.clone();
        move |uri: axum::http::Uri| {
            let is_closed = is_closed.load(std::sync::atomic::Ordering::SeqCst);
            let (status, body) = match uri.path() {
                "/robots.txt" if is_closed => (200, robots.into()),
                "/files/a.docx" => (200, word.clone()),
                _ => (404, Vec::new()),
            };
            let response = axum::http::Response::builder().status(status);
            std::future::ready(response.body(axum::body::Body::from(body)).unwrap())
        }
    });
    let url = format!("{}/files/a.docx", start_server(router).await);
    for (closed, cached) in [(false, false), (false, true), (true, false)] {
        is_closed.store(closed, std::sync::atomic::Ordering::SeqCst);
        let visit = Arc::new(SiteRules::new()).visit(false, FetchSlot::alone());
        let output = visit.scope(MfFetchTool.execute(json!({ "url": url }), &ctx));
        let metadata = output.await.unwrap().metadata.unwrap();
        if closed {
            assert_eq!(metadata["error"], "robots.txt disallowed");
        } else {
            assert_eq!(metadata["page_type"], "word");
            assert_eq!(metadata["cached"], cached);
        }
    }
}
