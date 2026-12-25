//! Inline tests for `research_adapter.rs` - compiled inside the module tree
//! via the `#[path]` delegation left in the source file
//! (ANTIPAT M2 inline-test migration; no behaviour change).

// One test pins the env-var fallback of `resolve_base_url`, which needs the
// Rust 2024 `unsafe` `std::env::set_var`; the workspace allows this only in
// test code, and the test is serialised by `serial_test::serial`.
#![allow(unsafe_code)]

// Scratch directories under target/temp/ (see target_temp.rs).
#[allow(clippy::duplicate_mod)] // each src-included test file loads the helper
#[path = "../target_temp.rs"]
mod target_temp;
#[path = "../text_pdf.rs"]
mod text_pdf;

use super::*;
use crate::tool::ToolOutput;

#[test]
fn test_parse_websearch_output_from_metadata() {
    let metadata = serde_json::json!({
        "query": "example query",
        "count": 2,
        "line_count": 6,
        "results": [
            {"title": "Example Site", "url": "https://example.com", "snippet": "A useful example page."},
            {"title": "Another Site", "url": "https://another.example.com", "snippet": ""}
        ]
    });
    let hits = codemason_tools_extended::websearch::hits_from_metadata(&metadata)
        .into_iter()
        .map(|r| WebSearchHit {
            title: r.title,
            url: r.url,
            snippet: r.snippet,
            matched_query: String::new(),
            search_tool: String::new(),
            search_engine: String::new(),
            author: r.author,
        })
        .collect::<Vec<_>>();
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].title, "Example Site");
    assert_eq!(hits[0].url, "https://example.com");
    assert_eq!(hits[0].snippet, "A useful example page.");
    assert_eq!(hits[1].title, "Another Site");
    assert_eq!(hits[1].url, "https://another.example.com");
}

#[test]
fn test_parse_websearch_output() {
    let text = "1. Example Site\n   https://example.com\n   A useful example page.\n2. Another Site\n   https://another.example.com\n";
    let hits = parse_websearch_output(text);
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].title, "Example Site");
    assert_eq!(hits[0].url, "https://example.com");
    assert_eq!(hits[0].snippet, "A useful example page.");
    assert_eq!(hits[1].title, "Another Site");
    assert_eq!(hits[1].url, "https://another.example.com");
}

#[test]
fn test_parse_grep_output() {
    let text =
        "5 matches in 2 files searched\n\nsrc/foo.rs:12:let x = 1;\nsrc/bar.rs:3:fn main() {}";
    let matches = parse_grep_output(text);
    assert_eq!(matches.len(), 2);
    assert_eq!(matches[0].line, 12);
    assert_eq!(matches[0].text, "let x = 1;");
    assert_eq!(matches[1].line, 3);
}

#[test]
fn test_parse_specs_list() {
    let text = "/project/specs/
├── auth-refactor/
├── model-router/
└── researchsystem/
";
    let ids = parse_specs_list(text);
    assert_eq!(ids, vec!["auth-refactor", "model-router", "researchsystem"]);
}

#[test]
fn test_parse_mf_fetch_youtube_body_extracts_title_and_transcript() {
    let content = "mf_fetch: https://www.youtube.com/watch?v=dQw4w9WgXcQ\nStatus: 200\nContent type: text/plain\n\nTitle: Never Gonna Give You Up\n\n[Intro]\nWe're no strangers to love\n[Verse 1]\nYou know the rules and so do I\n";
    let (title, transcript) = parse_mf_fetch_youtube_body(content).expect("parse succeeded");
    assert_eq!(title, "Never Gonna Give You Up");
    assert_eq!(
        transcript,
        "[Intro]\nWe're no strangers to love\n[Verse 1]\nYou know the rules and so do I"
    );
}

#[test]
fn test_parse_mf_fetch_youtube_body_missing_title_line_returns_none() {
    let content = "mf_fetch: https://example.com/\nStatus: 200\n\nSome plain content without a title prefix.\n";
    assert!(parse_mf_fetch_youtube_body(content).is_none());
}

#[test]
fn test_agent_web_fetch_tool_uses_mf_fetch_youtube_title() {
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct FakeMfFetchTool {
        called_with_youtube: AtomicBool,
    }

    #[async_trait]
    impl AgentTool for FakeMfFetchTool {
        fn name(&self) -> &'static str {
            "mf_fetch"
        }

        fn description(&self) -> &'static str {
            "fake"
        }

        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({})
        }

        fn permission_category(&self) -> &'static str {
            "web:read"
        }

        async fn execute(
            &self,
            input: serde_json::Value,
            _ctx: &AgentToolContext,
        ) -> Result<ToolOutput> {
            if input
                .get("url")
                .and_then(|v| v.as_str())
                .is_some_and(|u| u.contains("youtube.com"))
            {
                self.called_with_youtube.store(true, Ordering::SeqCst);
            }
            Ok(ToolOutput {
                content: "mf_fetch: https://www.youtube.com/watch?v=abc\nStatus: 200\nContent type: text/plain\n\nTitle: A Video Title\n\nTranscript line one\nTranscript line two".to_string(),
                metadata: Some(serde_json::json!({
                    "page_type": "youtube",
                    "content_type": "text/plain",
                    "title": "A Video Title",
                })),
            })
        }
    }

    let fake = Arc::new(FakeMfFetchTool {
        called_with_youtube: AtomicBool::new(false),
    });
    let rt = tokio::runtime::Runtime::new().expect("create runtime");
    let page = rt.block_on(async {
        let fetcher = AgentWebFetchTool {
            rules: no_site_rules(),
            no_rules: Mutex::default(),
            tool: fake.clone(),
            ctx: AgentToolContext {
                session_id: "test".to_string(),
                working_dir: std::env::current_dir().expect("current_dir"),
                event_bus: Arc::new(crate::event::EventBus::new(8)),
                storage: None,
                agent_manager: None,
                active_model: None,
                provider_registry: None,
                team_context: None,
                team_manager: None,
                code_index: None,
                bg_service: None,
                spec_manager: None,
                active_spec_id: None,
                config: None,
                allowed_roots: Vec::new(),
                tool_registry: Arc::new(crate::tool::create_default_registry()),
                read_timestamps: Arc::new(std::sync::RwLock::new(std::collections::HashMap::new())),
                cached_team_dir: Arc::new(std::sync::Mutex::new(None)),
                agent_role: crate::agent::AgentRole::Standard,
                user_input_pending: None,
                permission_checker: None,
                canonical_cache: Arc::new(codemason_tools_core::CanonicalPathCache::new()),
            },
            browser: RunBrowser::with(None),
            legacy_verifier: None,
        };
        fetcher
            .fetch("https://www.youtube.com/watch?v=abc")
            .await
            .expect("fetch succeeded")
    });
    assert!(fake.called_with_youtube.load(Ordering::SeqCst));
    assert_eq!(page.title, "A Video Title");
    assert_eq!(page.page_type.as_deref(), Some("youtube"));
    assert_eq!(page.content_type.as_deref(), Some("text/plain"));
    assert_eq!(&*page.body, "Transcript line one\nTranscript line two");
}

#[test]
fn test_agent_web_fetch_tool_youtube_error_output_fails_fetch() {
    // A YouTube watch page whose caption extraction failed: `mf_fetch`
    // reports it via metadata (`error` + `content_ok: false`) rather than
    // by aborting the tool call. The adapter must turn that into a fetch
    // error so the gatherer suppresses the video with the real reason
    // instead of storing the placeholder bracket text as the source body
    // and suppressing it later with an opaque "content too short" gate.
    use async_trait::async_trait;

    struct FakeYoutubeErrorTool;

    #[async_trait]
    impl AgentTool for FakeYoutubeErrorTool {
        fn name(&self) -> &'static str {
            "mf_fetch"
        }
        fn description(&self) -> &'static str {
            "fake"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({})
        }
        fn permission_category(&self) -> &'static str {
            "web:read"
        }
        async fn execute(
            &self,
            _input: serde_json::Value,
            _ctx: &AgentToolContext,
        ) -> Result<ToolOutput> {
            Ok(ToolOutput {
                content: "mf_fetch: https://www.youtube.com/watch?v=abc\nStatus: 200\nContent type: text/html\nPage type: youtube\nContent OK: false\nFetcher: http\n\nTitle: Some Video\n\n[YouTube transcript extraction failed: no caption tracks available for this YouTube video]".to_string(),
                metadata: Some(serde_json::json!({
                    "page_type": "youtube",
                    "content_type": "text/html",
                    "title": "Some Video",
                    "content_ok": false,
                    "next_action": "this video may not have captions; try a different source",
                    "error": "no caption tracks available for this YouTube video",
                })),
            })
        }
    }

    let rt = tokio::runtime::Runtime::new().expect("create runtime");
    let err = rt.block_on(async {
        let fetcher = AgentWebFetchTool {
            rules: no_site_rules(),
            no_rules: Mutex::default(),
            tool: Arc::new(FakeYoutubeErrorTool),
            ctx: test_tool_context(),
            browser: RunBrowser::with(None),
            legacy_verifier: None,
        };
        fetcher
            .fetch("https://www.youtube.com/watch?v=abc")
            .await
            .expect_err("youtube error output must fail the fetch")
    });
    assert!(
        err.to_string().contains("no caption tracks available"),
        "error should carry the real failure reason, got: {err}"
    );
}

#[test]
fn test_agent_web_fetch_tool_content_not_ok_fails_fetch() {
    // Generic mf_fetch failure metadata (e.g. an HTTP body-read error or a
    // youtube error output) carries `content_ok: false` without an
    // `error` string - the adapter falls back to `next_action` as the
    // failure reason.
    use async_trait::async_trait;

    struct FakeNotOkTool;

    #[async_trait]
    impl AgentTool for FakeNotOkTool {
        fn name(&self) -> &'static str {
            "mf_fetch"
        }
        fn description(&self) -> &'static str {
            "fake"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({})
        }
        fn permission_category(&self) -> &'static str {
            "web:read"
        }
        async fn execute(
            &self,
            _input: serde_json::Value,
            _ctx: &AgentToolContext,
        ) -> Result<ToolOutput> {
            Ok(ToolOutput {
                content: "mf_fetch: https://example.com\nStatus: 500\nContent type: text/html\nContent OK: false\n\nbroken".to_string(),
                metadata: Some(serde_json::json!({
                    "content_type": "text/html",
                    "content_ok": false,
                    "next_action": "retry, check connectivity, or try a different URL",
                    "extraction_method": "readability",
                })),
            })
        }
    }

    let rt = tokio::runtime::Runtime::new().expect("create runtime");
    let err = rt.block_on(async {
        let fetcher = AgentWebFetchTool {
            rules: no_site_rules(),
            no_rules: Mutex::default(),
            tool: Arc::new(FakeNotOkTool),
            ctx: test_tool_context(),
            browser: RunBrowser::with(None),
            legacy_verifier: None,
        };
        fetcher
            .fetch("https://example.com")
            .await
            .expect_err("content_ok=false output must fail the fetch")
    });
    assert!(
        err.to_string().contains("retry, check connectivity"),
        "error should use next_action as the reason, got: {err}"
    );
}

#[test]
fn test_agent_web_fetch_tool_content_not_ok_takes_priority_over_readability() {
    // A failed HTML fetch (`content_ok: false`, fallback extraction) must
    // be rejected with the mf_fetch failure reason - not the readability
    // message - because the page never produced real content at all.
    use async_trait::async_trait;

    struct FakeFailedHtmlTool;

    #[async_trait]
    impl AgentTool for FakeFailedHtmlTool {
        fn name(&self) -> &'static str {
            "mf_fetch"
        }
        fn description(&self) -> &'static str {
            "fake"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({})
        }
        fn permission_category(&self) -> &'static str {
            "web"
        }
        async fn execute(
            &self,
            _input: serde_json::Value,
            _ctx: &AgentToolContext,
        ) -> anyhow::Result<ToolOutput> {
            Ok(ToolOutput {
                content: "error placeholder body".to_string(),
                metadata: Some(serde_json::json!({
                    "content_type": "text/html",
                    "content_ok": false,
                    "error": "failed to read response body",
                    "extraction_method": "html2text",
                })),
            })
        }
    }

    let rt = tokio::runtime::Runtime::new().expect("create runtime");
    let err = rt.block_on(async {
        let fetcher = AgentWebFetchTool {
            rules: no_site_rules(),
            no_rules: Mutex::default(),
            tool: Arc::new(FakeFailedHtmlTool),
            ctx: test_tool_context(),
            browser: RunBrowser::with(None),
            legacy_verifier: None,
        };
        fetcher
            .fetch("https://example.com")
            .await
            .expect_err("failed fetch must error out")
    });
    let msg = err.to_string();
    assert!(
        msg.contains("failed to read response body"),
        "expected mf_fetch error reason, got: {msg}"
    );
    assert!(
        !msg.contains("readability"),
        "readability check must not run for failed fetches, got: {msg}"
    );
}

// -- Mandatory readability enforcement tests ----------------------------

/// Build a minimal `AgentToolContext` for fetch-adapter tests.
fn test_tool_context() -> AgentToolContext {
    AgentToolContext {
        session_id: "test".to_string(),
        working_dir: std::env::current_dir().expect("current_dir"),
        event_bus: Arc::new(crate::event::EventBus::new(8)),
        storage: None,
        agent_manager: None,
        active_model: None,
        provider_registry: None,
        team_context: None,
        team_manager: None,
        code_index: None,
        bg_service: None,
        spec_manager: None,
        active_spec_id: None,
        config: None,
        allowed_roots: Vec::new(),
        tool_registry: Arc::new(crate::tool::create_default_registry()),
        read_timestamps: Arc::new(std::sync::RwLock::new(std::collections::HashMap::new())),
        cached_team_dir: Arc::new(std::sync::Mutex::new(None)),
        agent_role: crate::agent::AgentRole::Standard,
        user_input_pending: None,
        permission_checker: None,
        canonical_cache: Arc::new(codemason_tools_core::CanonicalPathCache::new()),
    }
}

/// A fake `mf_fetch` tool whose `extraction_method` metadata is
/// configurable per test.
struct FakeMfFetch {
    extraction_method: Option<&'static str>,
    content_type: &'static str,
}

#[async_trait::async_trait]
impl AgentTool for FakeMfFetch {
    fn name(&self) -> &'static str {
        "mf_fetch"
    }
    fn description(&self) -> &'static str {
        "fake"
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({})
    }
    fn permission_category(&self) -> &'static str {
        "web"
    }
    async fn execute(
        &self,
        _input: serde_json::Value,
        _ctx: &AgentToolContext,
    ) -> anyhow::Result<ToolOutput> {
        let mut metadata = serde_json::json!({
            "content_type": self.content_type,
        });
        if let Some(method) = self.extraction_method {
            metadata["extraction_method"] = serde_json::json!(method);
        }
        Ok(ToolOutput {
            content: "Article body text extracted from the page".to_string(),
            metadata: Some(metadata),
        })
    }
}

/// A fake legacy `webfetch` tool.
struct FakeLegacyWebfetch;

#[async_trait::async_trait]
impl AgentTool for FakeLegacyWebfetch {
    fn name(&self) -> &'static str {
        "webfetch"
    }
    fn description(&self) -> &'static str {
        "fake"
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({})
    }
    fn permission_category(&self) -> &'static str {
        "web"
    }
    async fn execute(
        &self,
        _input: serde_json::Value,
        _ctx: &AgentToolContext,
    ) -> anyhow::Result<ToolOutput> {
        Ok(ToolOutput {
            content: "Fallback-extracted page text".to_string(),
            metadata: None,
        })
    }
}

/// A fake `mf_fetch` tool that records the requested URL and serves a
/// raw-text body, simulating the `raw.githubusercontent.com` endpoint.
#[derive(Default)]
struct RecordingMfFetch {
    requested_urls: std::sync::Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl AgentTool for RecordingMfFetch {
    fn name(&self) -> &'static str {
        "mf_fetch"
    }
    fn description(&self) -> &'static str {
        "fake"
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({})
    }
    fn permission_category(&self) -> &'static str {
        "web"
    }
    async fn execute(
        &self,
        input: serde_json::Value,
        _ctx: &AgentToolContext,
    ) -> anyhow::Result<ToolOutput> {
        let url = input
            .get("url")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        self.requested_urls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(url);
        Ok(ToolOutput {
            content: "raw file body".to_string(),
            metadata: Some(serde_json::json!({
                "content_type": "text/plain; charset=utf-8",
            })),
        })
    }
}

#[test]
fn test_mf_fetch_readability_method_accepted() {
    let fake = Arc::new(FakeMfFetch {
        extraction_method: Some("readability"),
        content_type: "text/html",
    });
    let rt = tokio::runtime::Runtime::new().unwrap();
    let page = rt.block_on(async {
        let fetcher = AgentWebFetchTool {
            rules: no_site_rules(),
            no_rules: Mutex::default(),
            tool: fake,
            ctx: test_tool_context(),
            browser: RunBrowser::with(None),
            legacy_verifier: None,
        };
        fetcher.fetch("https://example.com/article").await
    });
    assert!(
        page.is_ok(),
        "readability-extracted page must be accepted: {page:?}"
    );
}

#[test]
fn test_mf_fetch_html2text_fallback_rejected() {
    let fake = Arc::new(FakeMfFetch {
        extraction_method: Some("html2text"),
        content_type: "text/html",
    });
    let rt = tokio::runtime::Runtime::new().expect("create runtime");
    let result = rt.block_on(async {
        let fetcher = AgentWebFetchTool {
            rules: no_site_rules(),
            no_rules: Mutex::default(),
            tool: fake,
            ctx: test_tool_context(),
            browser: RunBrowser::with(None),
            legacy_verifier: None,
        };
        fetcher.fetch("https://example.com/article").await
    });
    let err = result.expect_err("html2text fallback must be rejected");
    assert!(
        err.to_string().contains("readability extraction failed"),
        "error should explain the readability requirement: {err}"
    );
    // The typed failure carries the fine-grained cause so the research
    // gatherer can break it out into the `extr` column.
    assert_eq!(
        err.downcast_ref::<FetchFailure>().map(|f| f.kind),
        Some(FetchFailureKind::Extraction),
        "readability rejection must be an Extraction FetchFailure: {err}"
    );
}

#[test]
fn test_fetch_failure_classifies_by_page_type_and_message() {
    assert_eq!(
        fetch_failure(Some("paywall"), "content_ok = false").kind,
        FetchFailureKind::AuthWall
    );
    assert_eq!(
        fetch_failure(Some("auth_wall"), "login required").kind,
        FetchFailureKind::AuthWall
    );
    assert_eq!(
        fetch_failure(Some("js_shell"), "no static content").kind,
        FetchFailureKind::JsShell
    );
    assert_eq!(
        fetch_failure(None, "request timed out after 30s").kind,
        FetchFailureKind::Timeout
    );
    assert_eq!(
        fetch_failure(None, "URL rejected by SSRF security check").kind,
        FetchFailureKind::SecurityBlocked
    );
    assert_eq!(
        fetch_failure(None, "HTTP status 404 not found").kind,
        FetchFailureKind::HttpStatus
    );
    assert_eq!(
        fetch_failure(None, "pdf extraction produced no text").kind,
        FetchFailureKind::Extraction
    );
    assert_eq!(
        fetch_failure(None, "connection reset by peer").kind,
        FetchFailureKind::Network
    );
}

#[test]
fn test_mf_fetch_missing_extraction_method_rejected() {
    // Older mf_fetch metadata (cache entries without the signal, manual
    // envelopes) must be treated as non-readability and rejected.
    let fake = Arc::new(FakeMfFetch {
        extraction_method: None,
        content_type: "text/html",
    });
    let rt = tokio::runtime::Runtime::new().expect("create runtime");
    let result = rt.block_on(async {
        let fetcher = AgentWebFetchTool {
            rules: no_site_rules(),
            no_rules: Mutex::default(),
            tool: fake,
            ctx: test_tool_context(),
            browser: RunBrowser::with(None),
            legacy_verifier: None,
        };
        fetcher.fetch("https://example.com/article").await
    });
    assert!(
        result.is_err(),
        "missing extraction_method must be rejected as non-readability"
    );
}

#[test]
fn test_mf_fetch_pdf_bypasses_readability_check() {
    // PDFs are extracted with pdf-extract instead of readability; the
    // mandatory guarantee only applies to HTML pages.
    let fake = Arc::new(FakeMfFetch {
        extraction_method: None,
        content_type: "application/pdf",
    });
    let rt = tokio::runtime::Runtime::new().expect("create runtime");
    let page = rt.block_on(async {
        let fetcher = AgentWebFetchTool {
            rules: no_site_rules(),
            no_rules: Mutex::default(),
            tool: fake,
            ctx: test_tool_context(),
            browser: RunBrowser::with(None),
            legacy_verifier: None,
        };
        fetcher.fetch("https://example.com/paper.pdf").await
    });
    assert!(
        page.is_ok(),
        "PDF sources must bypass the readability check: {page:?}"
    );
}

#[test]
fn test_mf_fetch_non_html_content_type_bypasses_readability_check() {
    // Non-HTML content types (e.g. `text/plain` from
    // raw.githubusercontent.com) are served verbatim by `mf_fetch` - no
    // extraction chain runs, so there is no fallback to reject. The body
    // IS the document content.
    let fake = Arc::new(FakeMfFetch {
        extraction_method: None,
        content_type: "text/plain; charset=utf-8",
    });
    let rt = tokio::runtime::Runtime::new().expect("create runtime");
    let page = rt.block_on(async {
        let fetcher = AgentWebFetchTool {
            rules: no_site_rules(),
            no_rules: Mutex::default(),
            tool: fake,
            ctx: test_tool_context(),
            browser: RunBrowser::with(None),
            legacy_verifier: None,
        };
        fetcher
            .fetch("https://raw.githubusercontent.com/o/r/main/README.md")
            .await
    });
    assert!(
        page.is_ok(),
        "text/plain sources must bypass the readability check: {page:?}"
    );
}

#[test]
fn test_normalize_github_blob_url_rewrites_to_raw() {
    let rewritten = normalize_github_blob_url(
        "https://github.com/MajorCommotion/hermes-agent-setup-guide/blob/main/HERMES-AGENT-SETUP-GUIDE.md",
    );
    assert_eq!(
        rewritten,
        "https://raw.githubusercontent.com/MajorCommotion/hermes-agent-setup-guide/main/HERMES-AGENT-SETUP-GUIDE.md"
    );
}

#[test]
fn test_normalize_github_blob_url_multi_segment_ref() {
    let rewritten =
        normalize_github_blob_url("https://github.com/o/r/blob/refs/heads/main/docs/guide.md");
    assert_eq!(
        rewritten,
        "https://raw.githubusercontent.com/o/r/refs/heads/main/docs/guide.md"
    );
}

#[test]
fn test_normalize_github_blob_url_leaves_non_blob_urls_unchanged() {
    // Repo root, issue, pull request, and short directory-listing URLs
    // must pass through untouched.
    for url in [
        "https://github.com/o/r",
        "https://github.com/o/r/issues/42",
        "https://github.com/o/r/pull/7",
        "https://github.com/o/r/blob/main",
        "https://example.com/blob/main/file.md",
    ] {
        assert_eq!(
            normalize_github_blob_url(url),
            url,
            "url must be unchanged: {url}"
        );
    }
}

#[test]
fn test_github_blob_fetch_uses_rewritten_raw_url() {
    // End-to-end: fetching a github.com blob URL must hit the rewritten
    // raw.githubusercontent.com URL, and the recorded page URL must be the
    // rewritten one.
    let fake = Arc::new(RecordingMfFetch::default());
    let rt = tokio::runtime::Runtime::new().expect("create runtime");
    let page = rt.block_on(async {
        let fetcher = AgentWebFetchTool {
            rules: no_site_rules(),
            no_rules: Mutex::default(),
            tool: fake,
            ctx: test_tool_context(),
            browser: RunBrowser::with(None),
            legacy_verifier: None,
        };
        fetcher
            .fetch(
                "https://github.com/MajorCommotion/hermes-agent-setup-guide/blob/main/HERMES-AGENT-SETUP-GUIDE.md",
            )
            .await
    });
    let page = page.expect("rewritten raw URL must be accepted");
    assert_eq!(
        page.url,
        "https://raw.githubusercontent.com/MajorCommotion/hermes-agent-setup-guide/main/HERMES-AGENT-SETUP-GUIDE.md"
    );
}

#[test]
fn test_legacy_webfetch_fallback_verified_rejected() {
    // When the legacy webfetch tool is used and the raw-HTML re-check
    // says readability could not extract, the page must be rejected.
    let rt = tokio::runtime::Runtime::new().expect("create runtime");
    let result = rt.block_on(async {
        let fetcher = AgentWebFetchTool {
            rules: no_site_rules(),
            no_rules: Mutex::default(),
            tool: Arc::new(FakeLegacyWebfetch),
            ctx: test_tool_context(),
            browser: RunBrowser::with(None),
            legacy_verifier: Some(Box::new(|| false)),
        };
        fetcher.fetch("https://example.com/article").await
    });
    assert!(
        result.is_err(),
        "legacy webfetch page failing the readability re-check must be rejected"
    );
}

#[test]
fn test_legacy_webfetch_fallback_verified_accepted() {
    let rt = tokio::runtime::Runtime::new().expect("create runtime");
    let page = rt.block_on(async {
        let fetcher = AgentWebFetchTool {
            rules: no_site_rules(),
            no_rules: Mutex::default(),
            tool: Arc::new(FakeLegacyWebfetch),
            ctx: test_tool_context(),
            browser: RunBrowser::with(None),
            legacy_verifier: Some(Box::new(|| true)),
        };
        fetcher.fetch("https://example.com/article").await
    });
    assert!(
        page.is_ok(),
        "legacy webfetch page passing the readability re-check must be accepted: {page:?}"
    );
}

#[test]
fn test_readability_extract_ok_on_article_html() {
    let body = "Readability is a content-extraction library. ".repeat(40);
    let html = format!(
        "<html><head><title>On Readability</title></head>\
         <body><article><h1>On Readability</h1><p>{body}</p></article></body></html>"
    );
    assert!(
        readability_extract_ok(&html, "https://example.com/on-readability"),
        "real readability must accept a long article page"
    );
}

#[test]
fn test_readability_extract_ok_rejects_nav_only_html() {
    // Tiny pages with no article body must not pass the readability check.
    let html =
        "<html><head><title>Nav</title></head><body><nav><a href='/'>home</a></nav></body></html>";
    assert!(
        !readability_extract_ok(html, "https://example.com/nav"),
        "nav-only page must fail the readability check"
    );
}

#[test]
fn test_readability_extract_ok_rejects_invalid_url() {
    let html = "<html><body><article><p>text</p></article></body></html>";
    assert!(!readability_extract_ok(html, "not-a-url"));
}

#[test]
fn test_build_research_session_wires_available_tools() {
    use crate::event::EventBus;
    use crate::tool::create_default_registry;
    let registry = Arc::new(create_default_registry());
    let manager = ResearchManager::new("research");
    let session = build_research_session(
        &registry,
        manager,
        "test-session".into(),
        std::env::current_dir().expect("current_dir"),
        Arc::new(EventBus::new(256)),
        None,
        None,
        None,
        None,
        None,
        codemason_research::DEFAULT_MAX_QUERIES,
    );
    // Debug output prints has_web/has_local flags.
    let debug = format!("{:?}", session);
    assert!(
        debug.contains("has_web: true"),
        "default registry should provide websearch+webfetch tools: {debug}"
    );
    assert!(
        debug.contains("has_local: true"),
        "default registry should provide glob/grep/read/list tools: {debug}"
    );
}

// -- Engine-exclusion adapter tests (spec researchnoacc, T-007) ---------

/// A fake search tool that records the JSON input it was invoked with and
/// emits a `results` array shaped like `mf_search` metadata.
struct RecordingSearchTool {
    tool_name: &'static str,
    inputs: std::sync::Mutex<Vec<serde_json::Value>>,
}

#[async_trait::async_trait]
impl AgentTool for RecordingSearchTool {
    fn name(&self) -> &'static str {
        self.tool_name
    }
    fn description(&self) -> &'static str {
        "fake search"
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({})
    }
    fn permission_category(&self) -> &'static str {
        "web"
    }
    async fn execute(
        &self,
        input: serde_json::Value,
        _ctx: &AgentToolContext,
    ) -> Result<ToolOutput> {
        self.inputs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(input);
        Ok(ToolOutput {
            content: "mf_search: \"q\"\nResults: 1\n".to_string(),
            metadata: Some(serde_json::json!({
                "results": [{
                    "title": "T",
                    "url": "https://example.com",
                    "snippet": "s",
                    "source": "wikipedia",
                    "search_engine": "wikipedia",
                }],
            })),
        })
    }
}

fn recording_search_adapter(
    tool_name: &'static str,
) -> (Arc<dyn AgentTool>, Arc<RecordingSearchTool>) {
    let concrete = Arc::new(RecordingSearchTool {
        tool_name,
        inputs: std::sync::Mutex::new(Vec::new()),
    });
    let as_dyn: Arc<dyn AgentTool> = concrete.clone();
    (as_dyn, concrete)
}

#[test]
fn test_adapter_forwards_exclusions_to_mf_search() {
    // FR-004/FR-006: the academic engine names must reach the underlying
    // `mf_search` call as its `exclude_engines` parameter.
    let (as_dyn, concrete) = recording_search_adapter("mf_search");
    let adapter = AgentWebSearchTool {
        tool: as_dyn,
        ctx: test_tool_context(),
        tool_name: "mf_search".to_string(),
        supports_exclusions: true,
    };

    let rt = tokio::runtime::Runtime::new().expect("create runtime");
    let hits = rt
        .block_on(adapter.search_with_exclusions("rust", 7, &["openalex"]))
        .expect("search should succeed");
    assert_eq!(hits.len(), 1);

    let inputs = concrete
        .inputs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(inputs.len(), 1);
    assert_eq!(
        inputs[0]["exclude_engines"],
        serde_json::json!(["openalex"])
    );
    assert_eq!(inputs[0]["query"], "rust");
    assert_eq!(inputs[0]["max_results"], 7);
}

#[test]
fn test_adapter_omits_exclusions_when_no_engines_named() {
    // FR-011: an empty exclusion list produces the original call shape.
    let (as_dyn, concrete) = recording_search_adapter("mf_search");
    let adapter = AgentWebSearchTool {
        tool: as_dyn,
        ctx: test_tool_context(),
        tool_name: "mf_search".to_string(),
        supports_exclusions: true,
    };

    let rt = tokio::runtime::Runtime::new().expect("create runtime");
    rt.block_on(adapter.search_with_exclusions("rust", 5, &[]))
        .expect("search should succeed");

    let inputs = concrete
        .inputs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert!(
        inputs[0].get("exclude_engines").is_none(),
        "no exclusion parameter should be sent when nothing is excluded"
    );
}

#[test]
fn test_adapter_omits_exclusions_for_legacy_websearch() {
    // The legacy `websearch` schema is `additionalProperties: false`, so
    // the exclusion parameter must never be sent to it (FR-004, FR-011).
    let (as_dyn, concrete) = recording_search_adapter("websearch");
    let adapter = AgentWebSearchTool {
        tool: as_dyn,
        ctx: test_tool_context(),
        tool_name: "websearch".to_string(),
        supports_exclusions: false,
    };

    let rt = tokio::runtime::Runtime::new().expect("create runtime");
    rt.block_on(adapter.search_with_exclusions("rust", 5, &["openalex"]))
        .expect("search should succeed");

    let inputs = concrete
        .inputs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert!(
        inputs[0].get("exclude_engines").is_none(),
        "legacy websearch must not receive the exclusion parameter"
    );
}

#[test]
fn test_adapter_base_search_never_sends_exclusions() {
    // The base `search` path (no exclusions) keeps the pre-change shape.
    let (as_dyn, concrete) = recording_search_adapter("mf_search");
    let adapter = AgentWebSearchTool {
        tool: as_dyn,
        ctx: test_tool_context(),
        tool_name: "mf_search".to_string(),
        supports_exclusions: true,
    };

    let rt = tokio::runtime::Runtime::new().expect("create runtime");
    rt.block_on(adapter.search("rust", 5))
        .expect("search should succeed");

    let inputs = concrete
        .inputs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert!(inputs[0].get("exclude_engines").is_none());
}

#[test]
fn test_parse_mf_search_metadata_extracts_hits_and_engine_provenance() {
    let metadata = serde_json::json!({
        "query": "rust lifetimes",
        "results": [
            {
                "title": "Rust Lifetimes",
                "url": "https://doc.rust-lang.org/nomicon/lifetimes.html",
                "snippet": "A deep dive into lifetimes.",
                "source": "openalex, wikipedia",
                "search_engine": "openalex, wikipedia",
                "position": 1,
                "relevance_score": 0.95,
                "fetch_relevance": "high",
                "engines_consensus": 2
            }
        ]
    });
    let hits = parse_mf_search_metadata(&metadata, "mf_search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].title, "Rust Lifetimes");
    assert_eq!(
        hits[0].url,
        "https://doc.rust-lang.org/nomicon/lifetimes.html"
    );
    assert_eq!(hits[0].snippet, "A deep dive into lifetimes.");
    assert_eq!(hits[0].search_tool, "mf_search");
    assert_eq!(hits[0].search_engine, "openalex, wikipedia");
}

#[test]
fn test_parse_mf_search_metadata_falls_back_to_source_field() {
    let metadata = serde_json::json!({
        "results": [
            {
                "title": "No engine field",
                "url": "https://example.com",
                "snippet": "fallback",
                "source": "wikipedia"
            }
        ]
    });
    let hits = parse_mf_search_metadata(&metadata, "mf_search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].search_engine, "wikipedia");
}

#[test]
fn test_parse_mf_search_metadata_returns_empty_on_missing_results() {
    let hits = parse_mf_search_metadata(&serde_json::json!({"query": "x"}), "mf_search");
    assert!(
        hits.is_empty(),
        "no in-project files should match an unrelated topic"
    );
}

/// A fake `mf_fetch` returning a readability-extracted HTML envelope, with or
/// without a publication date in its metadata.
struct EnvelopeMfFetch {
    published_time: Option<&'static str>,
}

#[async_trait::async_trait]
impl AgentTool for EnvelopeMfFetch {
    fn name(&self) -> &'static str {
        "mf_fetch"
    }
    fn description(&self) -> &'static str {
        "fake"
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({})
    }
    fn permission_category(&self) -> &'static str {
        "web:read"
    }
    async fn execute(
        &self,
        _input: serde_json::Value,
        _ctx: &AgentToolContext,
    ) -> Result<ToolOutput> {
        let envelope = serde_json::json!({
            "content": "Article body. ".repeat(40),
            "content_type": "text/html",
            "metadata": {
                "title": "An article",
                "author": "A. Writer",
                "published_time": self.published_time,
            },
        });
        Ok(ToolOutput {
            content: envelope.to_string(),
            metadata: Some(serde_json::json!({
                "content_type": "text/html",
                "extraction_method": "readability",
            })),
        })
    }
}

/// Rules of sites that have no rule files, without a request for one.
fn no_site_rules() -> Arc<SiteRules> {
    site_rules(&[])
}

/// Rules from robots.txt texts by address. Any other site has none.
fn site_rules(robots: &[(&str, &str)]) -> Arc<SiteRules> {
    struct Files(std::collections::HashMap<String, String>);

    #[async_trait::async_trait]
    impl RuleReader for Files {
        async fn read(&self, url: &url::Url) -> RuleText {
            let text = self.0.get(url.as_str()).cloned();
            text.map_or(RuleText::Missing, RuleText::Text)
        }
    }

    let files = robots.iter();
    let files = files.map(|(url, text)| ((*url).to_string(), (*text).to_string()));
    Arc::new(SiteRules::with_reader(Arc::new(Files(files.collect()))))
}

/// Serve every connection on a loopback port with a small HTML page that has
/// a publication date, and count the connections.
async fn counting_html_server() -> (String, Arc<std::sync::atomic::AtomicUsize>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = hits.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut buf = [0_u8; 1024];
            let _ = socket.read(&mut buf).await;
            let html = "<html><head><meta property=\"article:published_time\" \
                        content=\"2020-03-04T00:00:00Z\"></head><body>x</body></html>";
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{html}",
                html.len()
            );
            let _ = socket.write_all(reply.as_bytes()).await;
        }
    });
    (format!("http://{addr}/article"), hits)
}

/// R-14: a page whose `mf_fetch` envelope already carries a publication date
/// is not downloaded a second time for its `<head>`, and keeps the
/// envelope's date.
#[tokio::test]
async fn test_research_adapter_fetch_skips_head_fetch_when_envelope_has_date() {
    let (url, hits) = counting_html_server().await;
    let fetcher = AgentWebFetchTool {
        rules: no_site_rules(),
        no_rules: Mutex::default(),
        tool: Arc::new(EnvelopeMfFetch {
            published_time: Some("2024-05-06T00:00:00Z"),
        }),
        ctx: test_tool_context(),
        browser: RunBrowser::with(None),
        legacy_verifier: None,
    };
    let page = fetcher.fetch(&url).await.expect("fetch succeeds");
    assert_eq!(
        page.published_at.map(|d| d.to_rfc3339()),
        Some("2024-05-06T00:00:00+00:00".to_string())
    );
    assert_eq!(page.author.as_deref(), Some("A. Writer"));
    assert_eq!(
        hits.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "the page must not be downloaded a second time"
    );
}

// -- Site rules -----------------------------------------------------------

/// A site on localhost: `/a` redirects to `/private`, every other address is a
/// page with a date. The requests are logged.
async fn site_with_a_private_page(
    robots: &'static str,
) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
    use axum::response::{Html, IntoResponse, Redirect};
    // SAFETY: the callers are `#[serial]`.
    unsafe { std::env::set_var("CODEMASON_TOOLS_EXTENDED_TEST_NO_SSRF", "1") };
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let requests = log.clone();
    let router = axum::Router::new().fallback(move |uri: axum::http::Uri| {
        requests.lock().unwrap().push(uri.path().to_string());
        async move {
            match uri.path() {
                "/robots.txt" => robots.into_response(),
                "/.well-known/agents.txt" | "/agents.txt" => {
                    axum::http::StatusCode::NOT_FOUND.into_response()
                }
                "/a" => Redirect::temporary("/private").into_response(),
                _ => Html(
                    "<html><head><meta property=\"article:published_time\" \
                     content=\"2020-03-04T00:00:00Z\"></head><body>x</body></html>",
                )
                .into_response(),
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (base, log)
}

fn undated_fetcher(rules: Arc<SiteRules>) -> AgentWebFetchTool {
    AgentWebFetchTool {
        rules,
        no_rules: Mutex::default(),
        tool: Arc::new(EnvelopeMfFetch {
            published_time: None,
        }),
        ctx: test_tool_context(),
        browser: RunBrowser::with(None),
        legacy_verifier: None,
    }
}

fn is_site_rules(error: &anyhow::Error) -> bool {
    let failure = error.downcast_ref::<FetchFailure>();
    failure.is_some_and(|failure| failure.kind == FetchFailureKind::SiteRules)
}

/// The adapter checks the page before the tool runs, whatever the tool does.
#[tokio::test]
#[serial_test::serial]
async fn test_a_refused_page_does_not_reach_the_tool() {
    let (site, log) = site_with_a_private_page("User-agent: *\nDisallow: /private\n").await;
    let fetcher = undated_fetcher(Arc::new(SiteRules::new()));
    let requests = || log.lock().unwrap().clone();

    let error = fetcher.fetch(&format!("{site}/private")).await.unwrap_err();
    assert!(is_site_rules(&error), "{error:?}");
    assert_eq!(error.to_string(), "not allowed by the site's robots.txt");
    assert!(!requests().contains(&"/private".to_string()));
}

/// A site whose rules cannot be read is skipped, and told apart from one that
/// says no.
#[tokio::test]
async fn test_unreadable_site_rules_have_their_own_kind() {
    struct Down;

    #[async_trait::async_trait]
    impl RuleReader for Down {
        async fn read(&self, _url: &url::Url) -> RuleText {
            RuleText::Unreadable
        }
    }

    let fetcher = undated_fetcher(Arc::new(SiteRules::with_reader(Arc::new(Down))));
    let error = fetcher
        .fetch("https://site.invalid/page")
        .await
        .unwrap_err();
    let failure = error.downcast_ref::<FetchFailure>().unwrap();
    assert_eq!(failure.kind, FetchFailureKind::SiteRulesUnreadable);
    assert_eq!(error.to_string(), "the site's robots.txt could not be read");
}

/// The agent's own `mf_fetch` gets the rules of a run, and the refusal reaches
/// the gatherer with its own kind.
#[tokio::test]
#[serial_test::serial]
async fn test_the_registry_tool_keeps_to_the_rules_of_a_run() {
    let (site, log) = site_with_a_private_page("User-agent: *\nDisallow: /private\n").await;
    let dir = target_temp::test_temp_dir().unwrap();
    let mut ctx = test_tool_context();
    ctx.working_dir = dir.path().to_path_buf();
    let fetcher = AgentWebFetchTool {
        rules: Arc::new(SiteRules::new()),
        no_rules: Mutex::default(),
        tool: crate::tool::create_default_registry()
            .get("mf_fetch")
            .unwrap(),
        ctx,
        browser: RunBrowser::with(None),
        legacy_verifier: None,
    };
    let error = fetcher.fetch(&format!("{site}/a")).await.unwrap_err();
    assert!(is_site_rules(&error), "{error:?}");
    let requests = log.lock().unwrap().clone();
    assert!(requests.contains(&"/a".to_string()));
    assert!(!requests.contains(&"/private".to_string()), "{requests:?}");
}

/// A site on localhost that asks for `delay` seconds between pages. `/page/..` is
/// an article whose date is only in its text, and `/page/paper.pdf` a PDF. The
/// page requests are logged.
async fn site_with_a_crawl_delay(delay: u32) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
    use axum::http::StatusCode;
    use axum::response::{Html, IntoResponse};
    // SAFETY: the callers are `#[serial]`.
    unsafe { std::env::set_var("CODEMASON_TOOLS_EXTENDED_TEST_NO_SSRF", "1") };
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let requests = log.clone();
    let router = axum::Router::new().fallback(move |uri: axum::http::Uri| {
        let path = uri.path().to_string();
        if path.starts_with("/page/") {
            requests.lock().unwrap().push(path.clone());
        }
        async move {
            if path == "/robots.txt" {
                format!("User-agent: *\nCrawl-delay: {delay}\n").into_response()
            } else if path == "/page/paper.pdf" {
                let pdf = text_pdf::text_pdf(&["The text of the paper, line by line."; 20]);
                ([("content-type", "application/pdf")], pdf).into_response()
            } else if path.starts_with("/page/") {
                let words = "The text of the page, which has a number of words. ".repeat(20);
                Html(format!(
                    "<html><head><title>A page</title></head><body><article>\
                     <time datetime=\"2020-03-04T00:00:00Z\">4 March</time>\
                     <p>{words}</p></article></body></html>"
                ))
                .into_response()
            } else {
                StatusCode::NOT_FOUND.into_response()
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (base, log)
}

/// The adapter of a new run with the agent's own `mf_fetch`, whose cache is in
/// `dir`.
fn run_fetcher(dir: &tempfile::TempDir) -> AgentWebFetchTool {
    let mut ctx = test_tool_context();
    ctx.working_dir = dir.path().to_path_buf();
    AgentWebFetchTool {
        rules: Arc::new(SiteRules::new()),
        no_rules: Mutex::default(),
        tool: crate::tool::create_default_registry()
            .get("mf_fetch")
            .unwrap(),
        ctx,
        browser: RunBrowser::with(None),
        legacy_verifier: None,
    }
}

/// Finds every address with every search.
struct Finds(Vec<String>);

#[async_trait::async_trait]
impl WebSearchTool for Finds {
    async fn search(&self, query: &str, max: usize) -> Result<Vec<WebSearchHit>> {
        let hits = self.0.iter().take(max).map(|url| WebSearchHit {
            url: url.clone(),
            title: query.into(),
            snippet: query.into(),
            matched_query: query.into(),
            search_tool: String::new(),
            search_engine: String::new(),
            author: None,
        });
        Ok(hits.collect())
    }
}

/// Five pages without a date in their head, at 0, 10, 20, 30 and 40 seconds. A
/// request for the date, in a turn of its own, would keep all of them past the
/// deadline.
#[tokio::test(start_paused = true)]
#[serial_test::serial]
async fn test_pages_read_from_a_site_with_a_crawl_delay_are_captured() {
    let (site, log) = site_with_a_crawl_delay(10).await;
    let pages: Vec<_> = (1..=5).map(|n| format!("{site}/page/{n}")).collect();
    let dir = target_temp::test_temp_dir().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(45);
    let web = WebGatherer::new(Arc::new(Finds(pages)), Arc::new(run_fetcher(&dir)))
        .with_keep_low_relevance(true)
        .with_phase_deadline(Some(deadline));
    let sources = web.gather("pages", 5).await.unwrap();
    assert_eq!(log.lock().unwrap().len(), 5, "one request a page");
    assert_eq!(sources.len(), 5, "every page read is captured");
}

/// A link of a site without a delay leads to a PDF on a site with one. A PDF has
/// no date to ask for, and the request would wait for a turn past the deadline.
#[tokio::test(start_paused = true)]
#[serial_test::serial]
async fn test_a_pdf_behind_a_redirect_takes_no_second_request() {
    let (publisher, log) = site_with_a_crawl_delay(10).await;
    let target = format!("{publisher}/page/paper.pdf");
    let router = axum::Router::new().route(
        "/paper",
        axum::routing::get(move || async move { axum::response::Redirect::temporary(&target) }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let link = format!("http://{}/paper", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let dir = target_temp::test_temp_dir().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(9);
    let web = WebGatherer::new(Arc::new(Finds(vec![link])), Arc::new(run_fetcher(&dir)))
        .with_keep_low_relevance(true)
        .with_phase_deadline(Some(deadline));
    let sources = web.gather("paper", 5).await.unwrap();
    assert_eq!(sources.len(), 1, "the PDF read is captured");
    assert_eq!(*log.lock().unwrap(), ["/page/paper.pdf"]);
}

/// The date in the page's text comes from the request that read the page. It is
/// known in a later run too, which has the page from the cache.
#[tokio::test(start_paused = true)]
#[serial_test::serial]
async fn test_the_date_of_a_page_takes_no_second_request() {
    for delay in [0, 10, 60] {
        let (site, log) = site_with_a_crawl_delay(delay).await;
        let dir = target_temp::test_temp_dir().unwrap();
        for run in 1..=2 {
            let page = run_fetcher(&dir).fetch(&format!("{site}/page/1")).await;
            let date = page.unwrap().published_at.map(|date| date.to_rfc3339());
            assert_eq!(
                date.as_deref(),
                Some("2020-03-04T00:00:00+00:00"),
                "run {run}, delay {delay}"
            );
        }
        assert_eq!(*log.lock().unwrap(), ["/page/1"], "delay {delay}");
    }
}

/// `webfetch` does not say how it got the text, so the HTML is looked at again.
/// That takes no second request either.
#[tokio::test(start_paused = true)]
#[serial_test::serial]
async fn test_a_page_of_the_legacy_tool_takes_no_second_request() {
    let (site, log) = site_with_a_crawl_delay(10).await;
    let dir = target_temp::test_temp_dir().unwrap();
    let mut fetcher = run_fetcher(&dir);
    fetcher.tool = crate::tool::create_default_registry()
        .get("webfetch")
        .unwrap();
    let page = fetcher.fetch(&format!("{site}/page/1")).await.unwrap();
    assert!(page.published_at.is_some());
    assert_eq!(*log.lock().unwrap(), ["/page/1"]);
}

/// A tool that does not hand over the page's HTML: the adapter makes no request
/// of its own for the date.
#[tokio::test]
#[serial_test::serial]
async fn test_a_page_without_its_html_is_not_asked_for_again() {
    let (site, log) = site_with_a_private_page("").await;
    let fetcher = undated_fetcher(no_site_rules());
    let page = fetcher.fetch(&format!("{site}/open")).await.unwrap();
    assert_eq!(page.published_at, None);
    assert_eq!(log.lock().unwrap().len(), 0);
}

/// A page the user named is exempt from `ai-use=n`, and one a search found is
/// not.
#[tokio::test]
async fn test_ai_use_n_does_not_apply_to_a_named_page() {
    let robots = "User-agent: *\nContent-Usage: ai-use=n\n";
    let rules = site_rules(&[("https://site.invalid/robots.txt", robots)]);
    let fetcher = undated_fetcher(rules);
    let page = |user_named| {
        fetcher.fetch_page(PageRequest {
            url: "https://site.invalid/page",
            max_bytes: 100,
            user_named,
            ignore_site_rules: false,
            slot: FetchSlot::alone(),
        })
    };
    assert!(is_site_rules(&page(false).await.unwrap_err()));
    // Cut to the limit, with a note on that, from 560 bytes.
    let body = page(true).await.unwrap().body;
    assert!((100..300).contains(&body.len()), "{body}");
}

/// A run whose user turned the rules off reads every page, asks for no rule file
/// and says so in its notes. The next run keeps to the rules again.
#[tokio::test]
#[serial_test::serial]
async fn test_ignored_site_rules_are_not_read() {
    let (site, log) = site_with_a_private_page("User-agent: *\nDisallow: /").await;
    let dir = target_temp::test_temp_dir().unwrap();
    let mut fetcher = run_fetcher(&dir);
    // The page is only a letter long, which the tool's own reader would refuse.
    fetcher.legacy_verifier = Some(Box::new(|| true));
    fetcher.tool = crate::tool::create_default_registry()
        .get("webfetch")
        .unwrap();
    let url = format!("{site}/private");
    let page = |ignore_site_rules| {
        fetcher.fetch_page(PageRequest {
            url: &url,
            max_bytes: 10_000,
            user_named: false,
            ignore_site_rules,
            slot: FetchSlot::alone(),
        })
    };
    fetcher.start_run();
    page(true).await.unwrap();
    assert_eq!(*log.lock().unwrap(), ["/private"], "no rule file");
    let notes = fetcher.run_notes();
    assert!(notes[0].contains("robots.txt and agents.txt"), "{notes:?}");

    fetcher.start_run();
    assert!(is_site_rules(&page(false).await.unwrap_err()));
    assert_eq!(fetcher.run_notes(), Vec::<String>::new());
}

// -- resolve_base_url arms (2026-12-15 scan) ------------------------------

fn provider_config_with_base(base_url: &str) -> crate::ProviderConfig {
    serde_json::from_value(serde_json::json!({
        "api": { "base_url": base_url }
    }))
    .expect("provider config from json")
}

#[test]
fn test_resolve_base_url_storage_config_env_precedence() {
    let storage = Storage::open_in_memory().expect("storage");
    storage
        .set_setting("copilot_api_base", "https://storage.invalid/copilot")
        .expect("set setting");
    storage
        .set_setting("generic_openai_api_base", "https://storage.invalid/openai")
        .expect("set setting");
    storage
        .set_setting("azure_foundry_api_base", "https://storage.invalid/azure")
        .expect("set setting");

    // Copilot reads only the storage setting.
    assert_eq!(
        resolve_base_url("copilot", Some(&storage), None).as_deref(),
        Some("https://storage.invalid/copilot")
    );
    assert_eq!(resolve_base_url("copilot", None, None), None);

    // A storage value wins over the config fallback.
    let mut config = Config::default();
    config.provider.insert(
        "generic_openai".to_string(),
        provider_config_with_base("https://config.invalid/openai"),
    );
    config.provider.insert(
        "azure_foundry".to_string(),
        provider_config_with_base("https://config.invalid/azure"),
    );
    config.provider.insert(
        "openai_account".to_string(),
        provider_config_with_base("https://config.invalid/codex"),
    );
    assert_eq!(
        resolve_base_url("generic_openai", Some(&storage), Some(&config)).as_deref(),
        Some("https://storage.invalid/openai")
    );
    assert_eq!(
        resolve_base_url("azure_foundry", Some(&storage), Some(&config)).as_deref(),
        Some("https://storage.invalid/azure")
    );
    assert_eq!(
        resolve_base_url("openai_account", None, Some(&config)).as_deref(),
        Some("https://config.invalid/codex")
    );
    assert_eq!(
        resolve_base_url("openai_account", Some(&storage), Some(&config)).as_deref(),
        Some("https://config.invalid/codex")
    );

    storage
        .set_setting("openai_account_api_base", "https://storage.invalid/codex")
        .expect("set openai_account base");
    assert_eq!(
        resolve_base_url("openai_account", Some(&storage), Some(&config)).as_deref(),
        Some("https://storage.invalid/codex")
    );

    // A blank storage setting falls through to the config value.
    storage
        .set_setting("generic_openai_api_base", "   ")
        .expect("blank setting");
    storage
        .set_setting("azure_foundry_api_base", "")
        .expect("blank setting");
    assert_eq!(
        resolve_base_url("generic_openai", Some(&storage), Some(&config)).as_deref(),
        Some("https://config.invalid/openai")
    );
    assert_eq!(
        resolve_base_url("azure_foundry", Some(&storage), Some(&config)).as_deref(),
        Some("https://config.invalid/azure")
    );

    // No storage, no config -> the environment base URL (covered separately);
    // unknown providers have no arm even with storage and config populated.
    assert_eq!(
        resolve_base_url("unknown", Some(&storage), Some(&config)),
        None
    );
}

#[test]
#[serial_test::serial]
fn test_resolve_base_url_falls_back_to_environment_and_none() {
    let var = "GENERIC_OPENAI_API_BASE";
    let prev = std::env::var_os(var);
    // SAFETY: test-local env mutation, serialised by `#[serial_test::serial]`
    // and restored below.
    unsafe { std::env::set_var(var, "https://env.invalid/openai") };

    let from_env = resolve_base_url("generic_openai", None, None);
    let none_when_absent = {
        // SAFETY: same env mutation as above.
        unsafe { std::env::remove_var(var) };
        resolve_base_url("generic_openai", None, None)
    };

    // SAFETY: restore the value saved before the test ran.
    unsafe {
        match prev {
            Some(value) => std::env::set_var(var, value),
            None => std::env::remove_var(var),
        }
    }

    assert_eq!(from_env.as_deref(), Some("https://env.invalid/openai"));
    assert_eq!(none_when_absent, None, "no arm configured means None");
}

// -- search_with_date_bound (2026-12-15 scan) -----------------------------

#[test]
fn test_adapter_search_with_date_bound_forwards_exclusions_and_published_after() {
    let (as_dyn, concrete) = recording_search_adapter("mf_search");
    let adapter = AgentWebSearchTool {
        tool: as_dyn,
        ctx: test_tool_context(),
        tool_name: "mf_search".to_string(),
        supports_exclusions: true,
    };

    let rt = tokio::runtime::Runtime::new().expect("create runtime");
    rt.block_on(adapter.search_with_date_bound("rust", 7, &["openalex"], Some("2024-01-01")))
        .expect("search should succeed");

    let inputs = concrete
        .inputs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(inputs.len(), 1);
    assert_eq!(
        inputs[0]["exclude_engines"],
        serde_json::json!(["openalex"])
    );
    assert_eq!(inputs[0]["published_after"], "2024-01-01");
    assert_eq!(inputs[0]["query"], "rust");
    assert_eq!(inputs[0]["max_results"], 7);
}

#[test]
fn test_adapter_date_bound_is_omitted_for_legacy_websearch_and_when_none() {
    let (as_dyn, concrete) = recording_search_adapter("websearch");
    let legacy = AgentWebSearchTool {
        tool: as_dyn,
        ctx: test_tool_context(),
        tool_name: "websearch".to_string(),
        supports_exclusions: false,
    };
    let rt = tokio::runtime::Runtime::new().expect("create runtime");
    rt.block_on(legacy.search_with_date_bound("rust", 5, &["openalex"], Some("2024-01-01")))
        .expect("search should succeed");
    {
        let inputs = concrete
            .inputs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(inputs[0].get("exclude_engines").is_none());
        assert!(
            inputs[0].get("published_after").is_none(),
            "legacy websearch rejects unknown properties, so no date bound is sent"
        );
    }

    let (as_dyn, concrete) = recording_search_adapter("mf_search");
    let modern = AgentWebSearchTool {
        tool: as_dyn,
        ctx: test_tool_context(),
        tool_name: "mf_search".to_string(),
        supports_exclusions: true,
    };
    rt.block_on(modern.search_with_date_bound("rust", 5, &["openalex"], None))
        .expect("search should succeed");
    let inputs = concrete
        .inputs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert!(inputs[0].get("published_after").is_none());
}

// --- sources that are files ------------------------------------------------

#[path = "../../../codemason-tools-extended/tests/office_files.rs"]
mod office_files;
use office_files::{docx, old_office, para, pptx, shape};

/// A site on localhost with these files: path, status, type and bytes.
async fn site_with_files(
    files: Vec<(&'static str, u16, &'static str, Vec<u8>)>,
) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
    // SAFETY: the callers are `#[serial]`.
    unsafe { std::env::set_var("CODEMASON_TOOLS_EXTENDED_TEST_NO_SSRF", "1") };
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let requests = log.clone();
    let router = axum::Router::new().fallback(move |uri: axum::http::Uri| {
        let file = files.iter().find(|(path, ..)| *path == uri.path());
        if file.is_some() {
            requests.lock().unwrap().push(uri.path().to_string());
        }
        let (status, kind, body) = file.map_or((404, "text/html", Vec::new()), |file| {
            (file.1, file.2, file.3.clone())
        });
        let response = axum::http::Response::builder().status(status);
        let response = response.header("content-type", kind);
        std::future::ready(response.body(axum::body::Body::from(body)).unwrap())
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (base, log)
}

const GENERAL: &str = "application/octet-stream";

fn an_article() -> Vec<u8> {
    let words = "The text of the page, which has a number of words. ".repeat(20);
    let page = format!(
        "<html><head><title>A page</title></head><body><article><p>{words}</p></article>\
         </body></html>"
    );
    page.into_bytes()
}

/// Files are captured with their kind and title, with one request each. From the
/// cache, in a later run, they are the same.
#[tokio::test]
#[serial_test::serial]
async fn test_files_are_captured_with_their_kind() {
    let text = "Small cars and their price. ".repeat(20);
    let word = docx(&(para("Title", "Letter") + &para("", &text)));
    let slides = pptx(&[(&(shape("title", "Show") + &shape("", &text)), "")]);
    let (site, log) = site_with_files(vec![
        ("/word", 200, GENERAL, word),
        ("/show", 200, GENERAL, slides),
        (
            "/notes.md",
            200,
            "text/plain",
            format!("# Notes\n\n{text}").into(),
        ),
        ("/page.pdf", 200, "text/html; charset=utf-8", an_article()),
        (
            "/paper.pdf",
            200,
            GENERAL,
            text_pdf::text_pdf(&[text.as_str(); 2]),
        ),
    ])
    .await;
    let dir = target_temp::test_temp_dir().unwrap();
    let kinds = [
        ("/word", "word", "Letter"),
        ("/show", "slides", "Show"),
        ("/notes.md", "text", "Notes"),
        ("/page.pdf", "page", "A page"),
        ("/paper.pdf", "pdf", ""),
    ];
    for run in 1..=2 {
        let pages = kinds.map(|(path, ..)| format!("{site}{path}"));
        let web = WebGatherer::new(Arc::new(Finds(pages.to_vec())), Arc::new(run_fetcher(&dir)))
            .with_keep_low_relevance(true);
        let sources = web.gather("small cars", 5).await.unwrap();
        for (path, kind, title) in kinds {
            let url = format!("{site}{path}");
            let source = sources.iter().find(|s| s.path_or_url() == url);
            let source = source.unwrap_or_else(|| panic!("run {run}: {path}"));
            assert_eq!(source.media_type(), kind, "run {run}: {path}");
            assert!(source.title().starts_with(title), "run {run}: {path}");
        }
    }
    let log = log.lock().unwrap();
    for (path, kind, _) in kinds {
        // A PDF is not kept in the cache of the tool.
        let expected = if kind == "pdf" { 2 } else { 1 };
        let asked = log.iter().filter(|asked| *asked == path).count();
        assert_eq!(asked, expected, "{path}");
    }
}

/// The reason is one for a person, and the failure is none of the network.
#[tokio::test]
#[serial_test::serial]
async fn test_a_file_that_is_skipped_says_why() {
    let text = "Not found, and more about it. ".repeat(20);
    let word = docx(&para("", "Text."));
    let (site, _) = site_with_files(vec![
        (
            "/old.doc",
            200,
            "application/msword",
            old_office("WordDocument"),
        ),
        ("/locked", 200, GENERAL, old_office("EncryptedPackage")),
        ("/cut.docx", 200, GENERAL, word[..word.len() / 2].to_vec()),
        ("/empty.docx", 200, GENERAL, docx("")),
        ("/missing.md", 404, "text/plain", text.into()),
        ("/data", 200, "application/json", b"{\"a\": 1}".to_vec()),
    ])
    .await;
    let dir = target_temp::test_temp_dir().unwrap();
    let fetcher = run_fetcher(&dir);
    for (path, kind, reason) in [
        (
            "/old.doc",
            FetchFailureKind::Extraction,
            "old Office format",
        ),
        ("/locked", FetchFailureKind::Extraction, "password"),
        ("/cut.docx", FetchFailureKind::Extraction, "damaged"),
        ("/empty.docx", FetchFailureKind::Extraction, "no text"),
        ("/missing.md", FetchFailureKind::HttpStatus, "404"),
        // As before: what is no page and no document is not taken.
        ("/data", FetchFailureKind::Extraction, "readability"),
    ] {
        let error = fetcher.fetch(&format!("{site}{path}")).await.unwrap_err();
        let failure = error.downcast_ref::<FetchFailure>().expect(path);
        assert_eq!(failure.kind, kind, "{path}: {error}");
        assert!(error.to_string().contains(reason), "{path}: {error}");
    }
}

/// Whatever type a server gives them, bytes that are no text are no source.
#[tokio::test]
#[serial_test::serial]
async fn test_no_binary_file_becomes_a_source() {
    let words = "Small cars and their price. ".repeat(20);
    let with =
        |start: &[u8]| [start, words.as_bytes(), &[0, 1, 2, 0xff], words.as_bytes()].concat();
    let png = with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
    let word = docx(&para("", &words));
    let mut cut = word[..word.len() / 2].to_vec();
    cut.extend(words.as_bytes());
    let old = old_office("WordDocument");
    let locked = old_office("EncryptedPackage");
    let files = vec![
        ("/old", 200, "text/plain", old.clone()),
        ("/old.md", 200, "text/markdown", old.clone()),
        ("/old-page", 200, "text/html", old),
        ("/locked", 200, "application/x-ole-storage", locked),
        ("/cut", 200, "text/plain", cut),
        ("/nul.txt", 200, "text/plain", with(b"")),
        ("/nul.md", 200, "text/markdown", with(b"# Title\n\n")),
        ("/picture", 200, GENERAL, png.clone()),
        ("/picture.txt", 200, "application/x-download", png.clone()),
        ("/picture.md", 200, "application/force-download", png),
        ("/page", 200, "text/html", an_article()),
        // These are read as the files they are.
        ("/word", 200, "text/plain", word),
        (
            "/paper",
            200,
            "text/plain",
            text_pdf::text_pdf(&[words.as_str(); 2]),
        ),
    ];
    let paths: Vec<&str> = files.iter().map(|(path, ..)| *path).collect();
    let (site, _) = site_with_files(files).await;
    let dir = target_temp::test_temp_dir().unwrap();
    let pages: Vec<String> = paths.iter().map(|path| format!("{site}{path}")).collect();
    let web = WebGatherer::new(Arc::new(Finds(pages)), Arc::new(run_fetcher(&dir)))
        .with_keep_low_relevance(true);
    let sources = web.gather("small cars", paths.len()).await.unwrap();
    let mut taken: Vec<_> = sources
        .iter()
        .map(|source| {
            let path = source.path_or_url().strip_prefix(&site).unwrap();
            (path.to_string(), source.media_type().to_string())
        })
        .collect();
    taken.sort();
    let expected = [("/page", "page"), ("/paper", "pdf"), ("/word", "word")];
    assert_eq!(
        taken,
        expected.map(|(path, kind)| (path.to_string(), kind.to_string()))
    );
    for source in &sources {
        assert!(!source.body().unwrap().contains(['\0', '\u{fffd}']));
    }
}

/// The legacy tool gives the bytes of a PDF as text.
#[tokio::test]
#[serial_test::serial]
async fn test_the_legacy_tool_takes_no_pdf() {
    let pdf = text_pdf::text_pdf(&["The text of the paper."; 30]);
    let (site, _) = site_with_files(vec![
        ("/paper.pdf", 200, "application/pdf", pdf),
        ("/page.pdf", 200, "text/html", an_article()),
    ])
    .await;
    let dir = target_temp::test_temp_dir().unwrap();
    let mut fetcher = run_fetcher(&dir);
    fetcher.tool = crate::tool::create_default_registry()
        .get("webfetch")
        .unwrap();
    let error = fetcher.fetch(&format!("{site}/paper.pdf")).await;
    assert!(error.unwrap_err().to_string().contains("cannot read"));
    let page = fetcher.fetch(&format!("{site}/page.pdf")).await.unwrap();
    assert_eq!(page.content_type.as_deref(), Some("text/html"));
}

// -- Pages built by JavaScript --------------------------------------------

use std::sync::atomic::{AtomicBool, Ordering};

/// Gives a page without a browser, and counts what it is asked for.
struct FakeRenderer {
    answer: std::result::Result<String, BrowserError>,
    opened: std::sync::Mutex<Vec<String>>,
    ended: AtomicBool,
}

impl FakeRenderer {
    fn new(answer: std::result::Result<String, BrowserError>) -> Arc<Self> {
        Arc::new(Self {
            answer,
            opened: std::sync::Mutex::default(),
            ended: AtomicBool::new(false),
        })
    }

    fn opened(&self) -> usize {
        self.opened.lock().unwrap().len()
    }
}

#[async_trait::async_trait]
impl PageRenderer for FakeRenderer {
    async fn render(
        &self,
        url: &str,
        _visit: &SiteVisit,
    ) -> std::result::Result<RenderedPage, BrowserError> {
        self.opened.lock().unwrap().push(url.to_string());
        self.answer.clone().map(|html| RenderedPage {
            url: format!("{url}#final"),
            status: 200,
            html,
        })
    }

    fn end(&self) {
        self.ended.store(true, Ordering::Relaxed);
    }
}

/// A site on localhost with this page at every address but the rule files.
async fn site_with(status: u16, page: String) -> String {
    use axum::response::{Html, IntoResponse};
    // SAFETY: the callers are `#[serial]`.
    unsafe { std::env::set_var("CODEMASON_TOOLS_EXTENDED_TEST_NO_SSRF", "1") };
    let status = axum::http::StatusCode::from_u16(status).unwrap();
    let router = axum::Router::new().fallback(move |uri: axum::http::Uri| {
        let page = page.clone();
        async move {
            if ["/robots.txt", "/agents.txt"].contains(&uri.path()) {
                axum::http::StatusCode::NOT_FOUND.into_response()
            } else {
                (status, Html(page)).into_response()
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    base
}

/// The adapter over the real `mf_fetch`, as a run has it.
fn fetcher_with(renderer: Option<Arc<dyn PageRenderer>>) -> (AgentWebFetchTool, tempfile::TempDir) {
    let dir = target_temp::test_temp_dir().unwrap();
    let mut ctx = test_tool_context();
    ctx.working_dir = dir.path().to_path_buf();
    let fetcher = AgentWebFetchTool {
        rules: no_site_rules(),
        no_rules: Mutex::default(),
        tool: crate::tool::create_default_registry()
            .get("mf_fetch")
            .unwrap(),
        ctx,
        browser: RunBrowser::with(renderer),
        legacy_verifier: None,
    };
    (fetcher, dir)
}

/// A page of `text` and as much script as a large application has.
fn scripted(text: &str) -> String {
    let script = "x".repeat(12_000);
    format!("<html><body><div id=root></div>{text}<script>/*{script}*/</script></body></html>")
}

const SHELL: &str = "<p>Loading</p>\
    <noscript>You need to enable JavaScript to run this app.</noscript>";

fn finished_page() -> String {
    let words = "The text that the script wrote, with a number of words. ".repeat(20);
    format!(
        "<html><head><title>The app</title></head><body>{SHELL}<article>\
         <time datetime=\"2020-03-04T00:00:00Z\">4 March</time><p>{words}</p>\
         <script>alert('not text')</script></article></body></html>"
    )
}

fn kind_of(error: &anyhow::Error) -> FetchFailureKind {
    error.downcast_ref::<FetchFailure>().unwrap().kind
}

#[tokio::test]
#[serial_test::serial]
async fn test_only_an_empty_shell_is_opened() {
    let renderer = FakeRenderer::new(Ok(finished_page()));
    let (fetcher, _dir) = fetcher_with(Some(renderer.clone()));
    let site = site_with(200, scripted(SHELL)).await;
    let url = format!("{site}/app");
    // Twice: the shell must not come from the cache as something else.
    for opened in 1..=2 {
        let page = fetcher.fetch(&url).await.unwrap();
        assert_eq!(page.url, url);
        assert_eq!(page.title, "The app");
        assert!(page.body.contains("The text that the script wrote"));
        assert!(!page.body.contains("not text"));
        let day = page.published_at.map(|at| at.date_naive().to_string());
        assert_eq!(day.as_deref(), Some("2020-03-04"));
        assert_eq!(renderer.opened(), opened);
    }

    let plain = site_with(200, finished_page()).await;
    fetcher.fetch(&format!("{plain}/page")).await.unwrap();
    assert_eq!(renderer.opened(), 2, "a page with text was opened");
    let error_page = site_with(503, scripted(SHELL)).await;
    assert!(fetcher.fetch(&format!("{error_page}/x")).await.is_err());
    assert_eq!(renderer.opened(), 2, "an error page was opened");
    assert_eq!(fetcher.run_notes(), Vec::<String>::new());
    fetcher.end_run();
    assert!(renderer.ended.load(Ordering::Relaxed));
}

#[tokio::test]
#[serial_test::serial]
async fn test_login_and_paywall_pages_are_not_opened() {
    let renderer = FakeRenderer::new(Ok(finished_page()));
    let (fetcher, _dir) = fetcher_with(Some(renderer.clone()));
    let bot_check = format!("{SHELL}<script>window._cf_chl_opt = {{}}</script>");
    for text in [
        "Please sign in to continue",
        "Subscribe to read",
        &bot_check,
    ] {
        let site = site_with(200, scripted(&format!("{text}{SHELL}"))).await;
        assert!(fetcher.fetch(&format!("{site}/x")).await.is_err(), "{text}");
        assert_eq!(renderer.opened(), 0, "{text}");
    }

    // What turns out to be one in the browser is skipped as that.
    let site = site_with(200, scripted(SHELL)).await;
    for (text, kind) in [
        (
            "<p>Please sign in to continue</p>",
            FetchFailureKind::AuthWall,
        ),
        ("<p>Subscribe to read</p>", FetchFailureKind::AuthWall),
        ("<p>Verify you are human</p>", FetchFailureKind::AuthWall),
        (SHELL, FetchFailureKind::JsShell),
    ] {
        let renderer = FakeRenderer::new(Ok(scripted(text)));
        let (fetcher, _dir) = fetcher_with(Some(renderer.clone()));
        let error = fetcher.fetch(&format!("{site}/x")).await.unwrap_err();
        assert_eq!(kind_of(&error), kind, "{text}: {error}");
        assert_eq!(renderer.opened(), 1);
    }
}

#[tokio::test]
#[serial_test::serial]
async fn test_without_a_browser_one_note_is_given() {
    let (fetcher, _dir) = fetcher_with(None);
    let site = site_with(200, scripted(SHELL)).await;
    assert_eq!(fetcher.run_notes(), Vec::<String>::new());
    for page in ["a", "b"] {
        let error = fetcher.fetch(&format!("{site}/{page}")).await.unwrap_err();
        assert_eq!(kind_of(&error), FetchFailureKind::JsShell);
    }
    let notes = fetcher.run_notes();
    assert_eq!(notes.len(), 1);
    for name in ["Chrome", "Chromium", "Edge"] {
        assert!(cfg!(windows) || notes[0].contains(name), "{notes:?}");
    }
    fetcher.start_run();
    assert_eq!(fetcher.run_notes(), Vec::<String>::new());
}

/// A browser that is there but does not start is noted once, with the reason.
#[tokio::test]
#[serial_test::serial]
async fn test_a_browser_that_does_not_start_is_noted_once() {
    let why = "the browser cannot start with its sandbox on this computer";
    let renderer = FakeRenderer::new(Err(BrowserError::CannotStart(why)));
    let (fetcher, _dir) = fetcher_with(Some(renderer));
    let site = site_with(200, scripted(SHELL)).await;
    for page in ["a", "b"] {
        assert!(fetcher.fetch(&format!("{site}/{page}")).await.is_err());
    }
    let notes = fetcher.run_notes();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains(why), "{notes:?}");
    fetcher.start_run();
    assert_eq!(fetcher.run_notes(), Vec::<String>::new());
}

#[tokio::test]
#[serial_test::serial]
async fn test_the_reason_of_the_browser_is_given() {
    let site = site_with(200, scripted(SHELL)).await;
    for (error, kind) in [
        (
            BrowserError::CannotStart("no sandbox"),
            FetchFailureKind::JsShell,
        ),
        (BrowserError::PagesUsed(10), FetchFailureKind::JsShell),
        (BrowserError::OutOfTime(20), FetchFailureKind::Timeout),
        (BrowserError::Status(404), FetchFailureKind::HttpStatus),
    ] {
        let (fetcher, _dir) = fetcher_with(Some(FakeRenderer::new(Err(error.clone()))));
        let failure = fetcher.fetch(&format!("{site}/x")).await.unwrap_err();
        assert_eq!(kind_of(&failure), kind);
        assert!(failure.to_string().contains(&error.to_string()));
    }
}

/// The way of a page through the installed browser, with its own scripts.
#[tokio::test(flavor = "multi_thread")]
#[serial_test::serial]
async fn real_browser_a_shell_becomes_a_source() {
    // As in `test_mf_browser.rs` of codemason-tools-extended.
    let skip = |why: &str| {
        let required = std::env::var_os("CODEMASON_TEST_BROWSER_REQUIRED");
        assert!(required.is_none(), "a browser is required: {why}");
        eprintln!("SKIPPED, nothing was tested: {why}");
    };
    let browser = match std::env::var_os("CODEMASON_TEST_BROWSER") {
        Some(program) => Some(PageBrowser::with_program(
            program.into(),
            Default::default(),
        )),
        None => PageBrowser::find(),
    };
    let Some(browser) = browser else {
        return skip("no browser is installed");
    };
    let words = "The text that the script wrote, with a number of words. ".repeat(20);
    let page = scripted(&format!(
        "{SHELL}<script>document.title = 'The app'; root.innerHTML = \
         `<article><p>{words}</p></article>`</script>"
    ));
    let site = site_with(200, page).await;
    let (fetcher, _dir) = fetcher_with(Some(Arc::new(browser)));
    let page = fetcher.fetch(&format!("{site}/app")).await;
    // Only a browser that does not start leaves a note here.
    if let Some(note) = fetcher.run_notes().first() {
        return skip(note);
    }
    let page = page.unwrap();
    assert_eq!(page.title, "The app");
    assert!(page.body.contains("The text that the script wrote"));
    fetcher.end_run();
}

/// A page that waits for the browser gives its place to other pages, and its time
/// stands still.
#[tokio::test]
#[serial_test::serial]
async fn test_a_page_in_the_browser_holds_no_place() {
    use codemason_tools_extended::masterfetch::fetch_slots::FetchSlots;

    /// Opens a page only when it is told to.
    struct Waits(tokio::sync::Notify);

    #[async_trait::async_trait]
    impl PageRenderer for Waits {
        async fn render(
            &self,
            url: &str,
            _visit: &SiteVisit,
        ) -> std::result::Result<RenderedPage, BrowserError> {
            self.0.notified().await;
            Ok(RenderedPage {
                url: url.to_string(),
                status: 200,
                html: finished_page(),
            })
        }

        fn end(&self) {}
    }

    let renderer = Arc::new(Waits(tokio::sync::Notify::new()));
    let (fetcher, _dir) = fetcher_with(Some(renderer.clone()));
    let shell = format!("{}/x", site_with(200, scripted(SHELL)).await);
    let plain = format!("{}/x", site_with(200, finished_page()).await);
    // One place for both.
    let slots = FetchSlots::new(1);
    let read = async |url: &str| {
        let slot = slots.slot();
        slot.enter().await;
        let request = PageRequest {
            url,
            max_bytes: usize::MAX,
            user_named: false,
            ignore_site_rules: false,
            slot: slot.clone(),
        };
        let page = fetcher.fetch_page(request).await;
        slot.leave();
        page.unwrap()
    };
    let other = async {
        // Asks for the place second, and gets it while the first page waits.
        tokio::task::yield_now().await;
        read(&plain).await;
        renderer.0.notify_one();
    };
    let (page, ()) = tokio::join!(read(&shell), other);
    assert!(page.body.contains("The text that the script wrote"));
}
