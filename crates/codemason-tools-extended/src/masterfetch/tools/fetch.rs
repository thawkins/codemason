//! `mf_fetch` tool - fetch any URL with content extraction and envelope signals.
//!
//! Implements FR-002 through FR-007, FR-019, FR-022, FR-025, FR-026, FR-028,
//! FR-029, FR-030.
//!
//! This tool fetches a URL via HTTP GET, extracts the main content as markdown
//! using `readability-rs` with `html2text` as fallback, computes Hound v10
//! envelope signals, and returns a structured `ToolOutput` with actionable
//! metadata. It also supports parallel bulk fetch via the `urls` array.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Instant;

use anyhow::Result;
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::super::MASTERFETCH_VERSION;
use super::super::browser::RenderedPage;
use super::super::cache::{CacheKey, ContentCache};
use super::super::envelope::build_envelope;
use super::super::extractor::{ExtractOptions, OutputFormat, extract, is_html};
use super::super::focus::focus_content;
use super::super::http::send_page_with_way;
use super::super::language::detect_language;
use super::super::links::classify_links;
use super::super::metadata::extract_metadata;
use super::super::pdf::{extract_pdf_text, extract_pdf_title};
use super::super::robots::{DEFAULT_USER_AGENT, RobotsChecker};
use super::super::security::validate_url;
use super::super::site_rules::{PAGE_HEAD_BYTES, SiteVisit};
use super::super::source_format::{
    MARKDOWN_TYPE, PLAIN_TYPE, SourceFormat, detect, document_page_type, file_name, file_text,
    markdown_title, office_type,
};
use super::super::urlnorm::normalise_url;
use super::super::youtube::{
    extract_transcript_from_watch_page, fallback_title_from_html, is_youtube_url,
};
use crate::masterfetch::{PageMetadata, PageType};
use crate::office_text::{OfficeError, OfficeKind, OfficeText, office_text};
use crate::{Tool, ToolContext, ToolOutput};
use codemason_types::strutil::truncate_bytes_no_ellipsis;

/// Fetch any URL with automatic content extraction and envelope signals: a page, a
/// PDF, a Word or PowerPoint file, or Markdown and other text.
///
/// HTTP-first with graceful degradation: anti-bot-protected pages return honest
/// `content_ok=false` with actionable `next_action` guidance. Supports bulk
/// fetch (`urls` array), `css_selector` narrowing, `focus` query filtering,
/// pagination, and format selection (markdown/html/text/raw).
pub struct MfFetchTool;

/// Default content cache file name inside `.codemason/`.
const CACHE_FILE_NAME: &str = "masterfetch_cache.db";

/// Maximum number of URLs fetched concurrently in a bulk request.
const BULK_CONCURRENCY: usize = 8;

/// Maximum number of URLs a single bulk `mf_fetch` call may request (SEC-040).
///
/// Without a cap, `buffer_unordered` retained every per-URL output (up to 16 MiB
/// each), so a long `urls` array was an LLM-driven memory growth vector.
const MAX_BULK_URLS: usize = 64;

/// Common parameters for a single `mf_fetch` invocation, shared across every
/// URL in a bulk request.
struct FetchParams {
    format: OutputFormat,
    css_selector: Option<String>,
    focus_query: Option<String>,
    max_content_chars: usize,
    offset: usize,
    include_links: bool,
    respect_robots: bool,
    cache_ttl: u64,
}

impl FetchParams {
    /// The settings of a call, with the defaults for what it leaves out.
    fn from_input(input: &Value) -> Self {
        Self {
            format: OutputFormat::parse_format(input["format"].as_str().unwrap_or("markdown")),
            css_selector: input["css_selector"].as_str().map(String::from),
            focus_query: input["focus"].as_str().map(String::from),
            max_content_chars: input["max_content_chars"].as_u64().unwrap_or(40_000) as usize,
            offset: input["offset"].as_u64().unwrap_or(0) as usize,
            include_links: input["include_links"].as_bool().unwrap_or(false),
            respect_robots: input["respect_robots"].as_bool().unwrap_or(false),
            cache_ttl: input["cache_ttl"].as_u64().unwrap_or(3600),
        }
    }
}

#[async_trait::async_trait]
impl Tool for MfFetchTool {
    fn name(&self) -> &'static str {
        "mf_fetch"
    }

    fn description(&self) -> &'static str {
        "Fetch any URL with automatic content extraction: web pages, PDF, Word \
             (.docx) and PowerPoint (.pptx) files, Markdown and plain text. Required \
             parameter: 'url' (single) or 'urls' (array) - at least one URL must be \
             provided. Optional 'format' (markdown/html/text/raw, default markdown), \
             'css_selector' scope narrowing, 'focus' BM25 query, 'max_content_chars', \
             'offset' pagination, 'include_links', 'respect_robots', and 'cache_ttl'. \
             Returns envelope signals: content_ok, page_type, next_action, source_type, \
             is_official, content_age_days, is_stale."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "url": {
                    "type": "string",
                    "description": "The URL to fetch (http:// or https://)"
                },
                "urls": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Array of URLs for parallel bulk fetch"
                },
                "format": {
                    "type": "string",
                    "enum": ["markdown", "html", "text", "raw"],
                    "description": "Output format (default: markdown)"
                },
                "css_selector": {
                    "type": "string",
                    "description": "CSS selector to narrow extraction scope"
                },
                "focus": {
                    "type": "string",
                    "description": "Query string for BM25-focused content filtering (post-extraction, no re-fetch)"
                },
                "max_content_chars": {
                    "type": "integer",
                    "description": "Maximum content characters (default: 40000, min: 500)"
                },
                "offset": {
                    "type": "integer",
                    "description": "Character offset to resume from for pagination"
                },
                "include_links": {
                    "type": "boolean",
                    "description": "Classify outgoing links into citations/navigation/external (default: false)"
                },
                "respect_robots": {
                    "type": "boolean",
                    "description": "Check robots.txt before fetching (default: false)"
                },
                "cache_ttl": {
                    "type": "integer",
                    "description": "Cache TTL in seconds (0 = bypass cache, default: 3600)"
                }
            },
            "additionalProperties": false
        })
    }
    fn permission_category(&self) -> &'static str {
        "web"
    }

    /// # Errors
    ///
    /// Returns an error if no `url` or `urls` parameter is supplied, or if the
    /// fetch pipeline encounters an unrecoverable failure. Graceful degradation
    /// (HTTP errors, bot blocks, auth walls) returns a `ToolOutput` with
    /// `content_ok=false` rather than an `Err`.
    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        // Collect target URLs from `url` and `urls`, deduplicating while
        // preserving order.
        let mut seen = HashSet::new();
        let mut urls = Vec::new();

        if let Some(url) = input["url"].as_str()
            && seen.insert(url.to_string())
        {
            urls.push(url.to_string());
        }

        if let Some(array) = input["urls"].as_array() {
            for value in array {
                if let Some(url) = value.as_str()
                    && seen.insert(url.to_string())
                {
                    urls.push(url.to_string());
                }
            }
        }

        if urls.is_empty() {
            anyhow::bail!("Missing required 'url' parameter");
        }
        // SEC-040: cap the bulk array so memory growth is bounded.
        if urls.len() > MAX_BULK_URLS {
            anyhow::bail!(
                "'urls' carries {} entries, over the {MAX_BULK_URLS}-URL bulk limit",
                urls.len()
            );
        }

        let params = FetchParams::from_input(&input);

        let cache = match open_cache(ctx).await {
            Ok(cache) => cache,
            Err(e) => {
                if urls.len() == 1 {
                    return Ok(fetch_error_output(
                        &urls[0],
                        0,
                        &format!("failed to open content cache: {e}"),
                    ));
                }
                return Ok(fetch_error_output(
                    &urls.join(", "),
                    0,
                    &format!("failed to open content cache: {e}"),
                ));
            }
        };

        if let Err(e) = crate::masterfetch::http::shared_client() {
            if urls.len() == 1 {
                return Ok(fetch_error_output(
                    &urls[0],
                    0,
                    &format!("failed to build HTTP client: {e}"),
                ));
            }
            return Ok(bulk_client_error_output(&urls, &e.to_string()));
        }

        // Single URL: return the familiar per-URL output for compatibility.
        if urls.len() == 1 {
            return Ok(fetch_one_url(&urls[0], &params, cache).await);
        }

        // Bulk fetch: run up to BULK_CONCURRENCY requests in parallel.
        let futures = urls.iter().cloned().map(|url| {
            let params_ref = &params;
            let cache_clone = cache.clone();
            async move {
                (
                    url.clone(),
                    fetch_one_url(&url, params_ref, cache_clone).await,
                )
            }
        });

        let results: Vec<(String, ToolOutput)> = futures::stream::iter(futures)
            .buffer_unordered(BULK_CONCURRENCY)
            .collect()
            .await;

        Ok(combine_outputs(results))
    }
}

/// `url = url` for a tracing event, with credentials masked.
///
/// A fetch target routinely carries `?access_token=...` or `user:pass@host`
/// (presigned links are the normal case for an open-access paper); the warn
/// paths fire on every robots.txt failure, so a raw value would persist the
/// token in the log.
fn masked_url(url: &str) -> String {
    codemason_types::sanitize::mask_url_credentials(url)
}

/// Fetch and extract a single URL.
///
/// This helper contains the full fetch pipeline for one target URL: SSRF
/// validation, optional robots.txt check, cache lookup, HTTP fetch, content
/// extraction, focus filtering, pagination, link classification, envelope
/// generation, and cache write-back.
async fn fetch_one_url(url: &str, params: &FetchParams, cache: ContentCache) -> ToolOutput {
    // FR-019: SSRF validation.
    if let Err(e) = validate_url(url) {
        return security_blocked_output(url, &e.to_string());
    }

    // The rules of a research run hold for a page in the cache too.
    let visit = SiteVisit::current();
    if let Some(visit) = &visit
        && visit.check(url).await.is_err()
    {
        return robots_blocked_output(url);
    }

    // FR-028: robots.txt check (when enabled).
    if params.respect_robots {
        let checker = RobotsChecker::new();
        match checker.is_allowed(url, DEFAULT_USER_AGENT).await {
            Ok(false) => {
                return robots_blocked_output(url);
            }
            Ok(true) => {}
            Err(e) => {
                tracing::warn!(url = %masked_url(url), error = %e, "mf_fetch: robots.txt check failed; allowing by default");
            }
        }
    }

    let start = Instant::now();
    let normalised_url = normalise_url(url).unwrap_or_else(|_| url.to_string());

    // FR-018: content cache lookup.
    // A page read under site rules has an entry of its own, a [`VisitedPage`].
    let read_as = if visit.is_some() { "+site-rules" } else { "" };
    let cache_key = CacheKey::new(&normalised_url)
        .with_extraction_type(format!("{}{read_as}", params.format))
        .with_css_selector(params.css_selector.clone());

    let mut cached = match params.cache_ttl {
        0 => None,
        _ => check_cache(&cache, &cache_key).await.unwrap_or_default(),
    };
    if let Some(visit) = &visit
        && let Some(mut entry) = cached.take()
        // INTENTIONAL: an entry that cannot be understood is none.
        && let Ok(page) = serde_json::from_str::<VisitedPage>(&entry.content)
    {
        if visit.check_way(&page.way).await.is_err() {
            return robots_blocked_output(url);
        }
        visit.keep_html(entry.status_code, &entry.content_type, &page.head);
        entry.content = page.text;
        cached = Some(entry);
    }
    if let Some(cached) = cached {
        return cached_output(
            &cached,
            &normalised_url,
            start.elapsed().as_millis() as u64,
            params.include_links,
        );
    }

    // FR-025: fetch via shared HTTP client.
    let (response, way) = match send_page_with_way(url, |request| request).await {
        Ok(sent) => sent,
        Err(e) => {
            return fetch_error_output(url, 0, &e.to_string());
        }
    };

    let status = response.status().as_u16();
    let sent_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    // SEC-tools-extended-006 (SECTASKS T-033): bound the body *while* reading.
    // `response.text()`/`bytes()` buffered the whole (transparently
    // decompressed) body before any size budget applied, so a gzip
    // decompression bomb could OOM the process.
    let declared = response.content_length().unwrap_or(0) as usize;
    if declared > MAX_FETCH_BODY_BYTES {
        return fetch_error_output(
            url,
            status,
            &format!(
                "too large to read: the response declares {declared} bytes, over the \
                 {MAX_FETCH_BODY_BYTES} byte cap"
            ),
        );
    }

    let is_youtube = is_youtube_url(url);

    let body_bytes =
        match crate::masterfetch::http::read_bytes_capped(response, MAX_FETCH_BODY_BYTES).await {
            Ok(b) => b,
            Err(e) => {
                return fetch_error_output(url, status, &e);
            }
        };

    let mut addresses: Vec<&str> = way.last().map(String::as_str).into_iter().collect();
    addresses.push(url);
    let format = detect(sent_type.as_deref(), &addresses, &body_bytes);
    let mut content_type = sent_type.unwrap_or_else(|| "text/html".to_string());
    // A page or a text can do without its end, a file cannot.
    let is_cut = body_bytes.len() > MAX_FETCH_BODY_BYTES;
    let total_size_bytes = body_bytes.len();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let (body, document_title) = match format {
        SourceFormat::Pdf | SourceFormat::Office if is_cut => {
            let reason = OfficeError::TooLarge.to_string();
            return document_error_output(url, status, &content_type, &reason);
        }
        SourceFormat::Pdf => {
            return pdf_tool_output(url, status, &content_type, &body_bytes, params).await;
        }
        SourceFormat::Office => match read_office(body_bytes).await {
            Ok((kind, document)) => {
                content_type = office_type(kind).to_string();
                (document.markdown, document.title)
            }
            Err(reason) => return document_error_output(url, status, &content_type, &reason),
        },
        SourceFormat::Markdown | SourceFormat::Plain => {
            if document_page_type(&content_type).is_none() {
                let is_markdown = format == SourceFormat::Markdown;
                let kind = if is_markdown {
                    MARKDOWN_TYPE
                } else {
                    PLAIN_TYPE
                };
                content_type = kind.to_string();
            }
            let Some(body) = file_text(&body_bytes) else {
                let reason = "the file is not a text, although its server or name says so";
                return document_error_output(url, status, &content_type, reason);
            };
            let title = markdown_title(&body);
            (body, title)
        }
        SourceFormat::Html => {
            if !is_html(&content_type) {
                content_type = "text/html".to_string();
            }
            (text(&body_bytes), None)
        }
        SourceFormat::Other => (text(&body_bytes), None),
    };
    let document = document_page_type(&content_type);
    if let Some(visit) = &visit {
        visit.keep_html(status, &content_type, &body);
    }

    if is_youtube && document.is_none() {
        return youtube_tool_output(url, status, &content_type, &body).await;
    }

    let answer = ReadAnswer {
        url,
        final_url: &normalised_url,
        addresses: &addresses,
        status,
        content_type: &content_type,
        body: &body,
        document_title,
        size: total_size_bytes,
        fetcher: "http",
        start,
    };
    let (output, read) = match answer.output(params) {
        Ok(read) => read,
        Err(output) => return output,
    };

    // FR-018: cache successful content, including structured page metadata
    // so cache hits can restore author/title/date for research outputs.

    // A research run opens a page that its scripts build in a browser. From the
    // cache it would not see that the page is one.
    let is_shell = visit.is_some() && read.page_type == PageType::JsShell.to_string();
    let content_type_for_cache = content_type.clone();
    let cache_ttl = params.cache_ttl;
    if read.content_ok && !is_shell && cache_ttl != 0 {
        let cache_body = if visit.is_some() {
            let head = truncate_bytes_no_ellipsis(&body, PAGE_HEAD_BYTES);
            let text = read.text.clone();
            json!(VisitedPage { way, head, text }).to_string()
        } else {
            read.text.clone()
        };
        let extraction_method_for_cache = read.extraction_method.clone();
        let key = cache_key.clone();
        let cache_clone = cache.clone();
        let cache_metadata = read.metadata.clone();
        let cache_join = tokio::task::spawn_blocking(move || {
            let method = Some(extraction_method_for_cache.as_str());
            if let Err(e) = cache_clone.set_cached_with_metadata(
                &key,
                &cache_body,
                true,
                status,
                &content_type_for_cache,
                cache_ttl,
                method,
                Some(&cache_metadata),
            ) {
                tracing::warn!(error = %e, "mf_fetch: failed to cache content");
            }
        })
        .await;
        if let Err(e) = cache_join {
            tracing::warn!(error = %e, "mf_fetch: cache-write blocking task failed");
        }
    }

    output
}

/// The answer of a site, a page or the text of a document, ready to be read.
struct ReadAnswer<'a> {
    /// The address asked for.
    url: &'a str,
    /// The address to report as the final one.
    final_url: &'a str,
    /// Addresses that can name a document without a title.
    addresses: &'a [&'a str],
    status: u16,
    content_type: &'a str,
    body: &'a str,
    /// The title in a document, which is no HTML.
    document_title: Option<String>,
    /// The bytes of the answer.
    size: usize,
    /// What fetched it.
    fetcher: &'static str,
    start: Instant,
}

/// What [`ReadAnswer::output`] took from an answer.
struct ReadText {
    text: String,
    metadata: PageMetadata,
    page_type: String,
    content_ok: bool,
    extraction_method: String,
}

impl ReadAnswer<'_> {
    /// Extract the text and the envelope signals.
    ///
    /// # Errors
    /// The output that says why there is no text.
    fn output(self, params: &FetchParams) -> Result<(ToolOutput, ReadText), ToolOutput> {
        let Self {
            url,
            final_url,
            addresses,
            status,
            content_type,
            body,
            document_title,
            size: total_size_bytes,
            fetcher: fetcher_used,
            start,
        } = self;
        // What a document has in it that looks like HTML says nothing about it.
        let document = document_page_type(content_type);
        let html = if document.is_some() { "" } else { body };

        // Build extraction options.
        // To support `offset`, extract enough content so we can slice from the
        // offset without re-fetching. We clamp to a sensible upper bound.
        let extract_max = (params.offset + params.max_content_chars).clamp(500, 2_000_000);
        let extract_opts = ExtractOptions {
            format: params.format,
            css_selector: params.css_selector.clone(),
            max_content_chars: extract_max,
        };

        let extract_result = match extract(body, url, content_type, &extract_opts) {
            Ok(r) => r,
            Err(e) => {
                return Err(selector_error_output(url, &e.to_string()));
            }
        };

        // FR-004: optional focus filtering (post-extraction).
        let focused = if let Some(ref query) = params.focus_query {
            focus_content(&extract_result.content, query)
        } else {
            extract_result.content.clone()
        };

        // Apply offset + max_content_chars for pagination.
        let total_extracted_chars = focused.chars().count();
        let display_content: String = focused
            .chars()
            .skip(params.offset)
            .take(params.max_content_chars)
            .collect();
        let is_truncated = total_extracted_chars > params.offset + params.max_content_chars;
        let next_offset = if is_truncated {
            params.offset + params.max_content_chars
        } else {
            0
        };

        // FR-006: structured metadata.
        let mut metadata = if document.is_some() {
            PageMetadata {
                title: document_title.or_else(|| addresses.iter().find_map(|at| file_name(at))),
                ..PageMetadata::default()
            }
        } else {
            extract_metadata(html)
        };
        // Detect the human language of the extracted text so downstream consumers
        // (e.g. the research References Index) can report it. Best-effort: empty
        // or non-linguistic content leaves the field as `None`.
        metadata.detected_language = detect_language(&display_content);

        // FR-007: outgoing link classification.
        let links = if params.include_links {
            classify_links(html, url, &metadata)
        } else {
            Default::default()
        };

        // FR-003 / FR-029 / FR-030: envelope signals.
        let content_ok = !display_content.trim().is_empty();
        let mut envelope = build_envelope(html, url, &metadata, content_ok, total_extracted_chars);
        if envelope.summary.is_empty() {
            envelope.summary = extract_result
                .title
                .clone()
                .or_else(|| metadata.title.clone())
                .unwrap_or_default();
        }

        let page_type = document.map_or_else(|| envelope.page_type.to_string(), str::to_string);

        let duration_ms = start.elapsed().as_millis() as u64;
        let extraction_method = extract_result.method.to_string();

        let content = format!(
            "mf_fetch: {url}\nStatus: {status}\nContent type: {content_type}\nPage type: {page_type}\nContent OK: {content_ok}\nFetcher: {fetcher_used}\n\n{display_content}"
        );

        let mut metadata_json = json!({
            "url": url,
            "final_url": final_url,
            "status": status,
            "content_ok": content_ok,
            "page_type": page_type,
            "source_type": envelope.source_type.to_string(),
            "is_official": envelope.is_official,
            "content_age_days": envelope.content_age_days,
            "is_stale": envelope.is_stale,
            "next_action": envelope.next_action,
            "summary": envelope.summary,
            "fetcher_used": fetcher_used,
            "extraction_method": extraction_method,
            "is_truncated": is_truncated,
            "next_offset": next_offset,
            "total_size_bytes": total_size_bytes,
            "total_extracted_chars": total_extracted_chars,
            "duration_ms": duration_ms,
            "cached": false,
            "detected_language": metadata.detected_language,
            "metadata": metadata,
            "version": MASTERFETCH_VERSION,
        });

        if document.is_some() {
            metadata_json["content_type"] = json!(content_type);
        }
        if let Some(obj) = metadata_json.as_object_mut()
            && params.include_links
        {
            obj.insert(
            "links".to_string(),
            json!({
                "citations": links.citations.iter().map(|l| json!({"href": l.href, "text": l.text, "rel": l.rel})).collect::<Vec<_>>(),
                "navigation": links.navigation.iter().map(|l| json!({"href": l.href, "text": l.text, "rel": l.rel})).collect::<Vec<_>>(),
                "external": links.external.iter().map(|l| json!({"href": l.href, "text": l.text, "rel": l.rel})).collect::<Vec<_>>(),
                "primary_source": links.primary_source,
            }),
        );
        }

        let output = ToolOutput {
            content,
            metadata: Some(metadata_json),
        };
        let read = ReadText {
            text: display_content,
            metadata,
            page_type,
            content_ok,
            extraction_method,
        };
        Ok((output, read))
    }
}

/// Read a page that a browser rendered, as `mf_fetch` with the default settings
/// reads one that it fetched. Nothing is cached.
///
/// Inside a [`SiteVisit`] the page's HTML is kept for [`SiteVisit::html`].
///
/// # Arguments
/// * `page` - the page. Its final address is the one that the output names.
#[must_use]
pub fn rendered_page_output(page: &RenderedPage) -> ToolOutput {
    const HTML: &str = "text/html";
    if let Some(visit) = SiteVisit::current() {
        visit.keep_html(page.status, HTML, &page.html);
    }
    let answer = ReadAnswer {
        url: &page.url,
        final_url: &page.url,
        addresses: &[],
        status: page.status,
        content_type: HTML,
        body: &page.html,
        document_title: None,
        size: page.html.len(),
        fetcher: "browser",
        start: Instant::now(),
    };
    match answer.output(&FetchParams::from_input(&Value::Null)) {
        Ok((output, _)) => output,
        Err(output) => output,
    }
}

/// Build a `ToolOutput` for a successfully fetched PDF.
///
/// Extracts text from the PDF bytes and returns it as the page body, with
/// metadata signals that identify the source as a PDF document.
async fn pdf_tool_output(
    url: &str,
    status: u16,
    content_type: &str,
    bytes: &[u8],
    params: &FetchParams,
) -> ToolOutput {
    let total_size_bytes = bytes.len();
    let start = Instant::now();
    let bytes_owned = bytes.to_vec();
    let read = move || {
        let text = extract_pdf_text(&bytes_owned)?;
        // INTENTIONAL: a title is optional, so a file that breaks its reader has none.
        let title = codemason_types::panic_guard::run(|| extract_pdf_title(&bytes_owned)).ok();
        anyhow::Ok((text, title.flatten()))
    };
    let (extracted, title) = match tokio::task::spawn_blocking(read).await {
        Ok(Ok(read)) => read,
        Ok(Err(e)) => {
            let has_password = format!("{e:#}").contains("password");
            let reason = if has_password {
                OfficeError::Password.to_string()
            } else {
                e.to_string()
            };
            return pdf_error_output(url, status, &reason);
        }
        Err(e) => {
            return pdf_error_output(url, status, &format!("PDF extraction task panicked: {e}"));
        }
    };
    let duration_ms = start.elapsed().as_millis() as u64;

    let total_extracted_chars = extracted.chars().count();
    let display_content: String = extracted
        .chars()
        .skip(params.offset)
        .take(params.max_content_chars)
        .collect();
    let is_truncated = total_extracted_chars > params.offset + params.max_content_chars;
    let next_offset = if is_truncated {
        params.offset + params.max_content_chars
    } else {
        0
    };
    let content_ok = !display_content.trim().is_empty();

    // Detect the human language of the extracted PDF text (best-effort).
    let detected_language = detect_language(&display_content);

    let content = format!(
        "mf_fetch: {url}\nStatus: {status}\nContent type: {content_type}\nPage type: pdf\nContent OK: {content_ok}\nFetcher: http\n\n{display_content}"
    );

    let pdf_metadata = json!({
        "title": title.clone(),
        "page_type": "pdf",
        "detected_language": detected_language.clone(),
    });
    let metadata_json = json!({
        "url": url,
        "status": status,
        "content_ok": content_ok,
        "content_type": content_type,
        "page_type": "pdf",
        "source_type": "unknown",
        "is_official": false,
        "content_age_days": -1,
        "is_stale": false,
        "next_action": if content_ok { "pdf text extracted" } else { "pdf extraction produced no text" },
        "summary": title.clone().unwrap_or_else(|| "PDF document".into()),
        "fetcher_used": "http",
        "is_truncated": is_truncated,
        "next_offset": next_offset,
        "total_size_bytes": total_size_bytes,
        "total_extracted_chars": total_extracted_chars,
        "duration_ms": duration_ms,
        "cached": false,
        "detected_language": detected_language,
        "metadata": pdf_metadata,
        "version": MASTERFETCH_VERSION,
    });

    ToolOutput {
        content,
        metadata: Some(metadata_json),
    }
}

/// Maximum bytes buffered from one `mf_fetch` response.
///
/// SEC-tools-extended-006 (SECTASKS T-033): 16 MiB of decompressed content is
/// far above any legitimate page or PDF and bounds the per-request footprint.
const MAX_FETCH_BODY_BYTES: usize = crate::masterfetch::http::MAX_RESPONSE_BODY_BYTES;

/// Read an Office file on a thread for blocking work. A caller that stops waiting
/// leaves work behind, which the limits of [`crate::office_text`] bound.
///
/// # Errors
/// The reason that the file gives no text, for the user.
async fn read_office(bytes: Vec<u8>) -> Result<(OfficeKind, OfficeText), String> {
    let read = move || codemason_types::panic_guard::run(|| office_text(&bytes));
    match tokio::task::spawn_blocking(read).await {
        Ok(Ok(read)) => read.map_err(|e| e.to_string()),
        // A panic in the reader of the package or of its XML.
        Ok(Err(_)) | Err(_) => Err(OfficeError::Damaged.to_string()),
    }
}

/// Build a `ToolOutput` for a file that cannot be read, with the `reason`.
fn document_error_output(url: &str, status: u16, content_type: &str, reason: &str) -> ToolOutput {
    let mut output = fetch_error_output(url, status, reason);
    if let Some(metadata) = &mut output.metadata {
        metadata["page_type"] = json!("document");
        metadata["content_type"] = json!(content_type);
        metadata["next_action"] = json!("try a different URL");
        metadata["fetcher_used"] = json!("http");
    }
    output.content = format!(
        "mf_fetch: {url}\nStatus: {status}\nContent type: {content_type}\nPage type: document\nContent OK: false\nFetcher: http\n\n[The file was not read: {reason}]"
    );
    output
}

/// Build a `ToolOutput` when PDF text extraction fails.
fn pdf_error_output(url: &str, status: u16, error: &str) -> ToolOutput {
    ToolOutput {
        content: format!(
            "mf_fetch: {url}\nStatus: {status}\nContent type: application/pdf\nPage type: pdf\nContent OK: false\nFetcher: http\n\n[PDF text extraction failed: {error}]"
        ),
        metadata: Some(json!({
            "url": url,
            "status": status,
            "content_ok": false,
            "content_type": "application/pdf",
            "page_type": "pdf",
            "source_type": "unknown",
            "is_official": false,
            "content_age_days": -1,
            "is_stale": false,
            "next_action": "try a different PDF URL or use a dedicated PDF reader",
            "summary": "PDF text extraction failed",
            "fetcher_used": "http",
            "is_truncated": false,
            "next_offset": 0,
            "total_size_bytes": 0,
            "total_extracted_chars": 0,
            "duration_ms": 0,
            "cached": false,
            "error": error,
            "version": MASTERFETCH_VERSION,
        })),
    }
}

/// Build a `ToolOutput` for a successfully transcribed YouTube video.
///
/// Parses the watch-page HTML for `ytInitialPlayerResponse`, fetches captions,
/// and returns the transcript as the page body.
async fn youtube_tool_output(url: &str, status: u16, content_type: &str, html: &str) -> ToolOutput {
    let total_size_bytes = html.len();
    let start = Instant::now();
    let (title, transcript) = match extract_transcript_from_watch_page(html).await {
        Ok(t) => t,
        Err(e) => {
            let fallback_title =
                fallback_title_from_html(html).unwrap_or_else(|| "YouTube video".to_string());
            return youtube_error_output(url, status, &fallback_title, &e.to_string());
        }
    };
    let duration_ms = start.elapsed().as_millis() as u64;

    let total_extracted_chars = transcript.chars().count();
    let content_ok = !transcript.trim().is_empty();

    // Detect the human language of the transcript (best-effort).
    let detected_language = detect_language(&transcript);

    let content = format!(
        "mf_fetch: {url}\nStatus: {status}\nContent type: {content_type}\nPage type: youtube\nContent OK: {content_ok}\nFetcher: http\n\nTitle: {title}\n\n{transcript}"
    );

    let yt_metadata = json!({
        "title": title.clone(),
        "page_type": "youtube",
        "detected_language": detected_language.clone(),
    });
    let metadata_json = json!({
        "url": url,
        "status": status,
        "content_ok": content_ok,
        "page_type": "youtube",
        "source_type": "unknown",
        "is_official": false,
        "content_age_days": -1,
        "is_stale": false,
        "next_action": if content_ok { "youtube transcript extracted" } else { "no captions available" },
        "summary": title.clone(),
        "fetcher_used": "http",
        "is_truncated": false,
        "next_offset": 0,
        "total_size_bytes": total_size_bytes,
        "total_extracted_chars": total_extracted_chars,
        "duration_ms": duration_ms,
        "cached": false,
        "detected_language": detected_language,
        "metadata": yt_metadata,
        "version": MASTERFETCH_VERSION,
    });

    ToolOutput {
        content,
        metadata: Some(metadata_json),
    }
}

/// Build a `ToolOutput` when YouTube transcript extraction fails.
fn youtube_error_output(url: &str, status: u16, title: &str, error: &str) -> ToolOutput {
    ToolOutput {
        content: format!(
            "mf_fetch: {url}\nStatus: {status}\nContent type: text/html\nPage type: youtube\nContent OK: false\nFetcher: http\n\nTitle: {title}\n\n[YouTube transcript extraction failed: {error}]"
        ),
        metadata: Some(json!({
            "url": url,
            "status": status,
            "content_ok": false,
            "page_type": "youtube",
            "source_type": "unknown",
            "is_official": false,
            "content_age_days": -1,
            "is_stale": false,
            "next_action": "this video may not have captions; try a different source",
            "summary": title,
            "fetcher_used": "http",
            "is_truncated": false,
            "next_offset": 0,
            "total_size_bytes": 0,
            "total_extracted_chars": 0,
            "duration_ms": 0,
            "cached": false,
            "error": error,
            "version": MASTERFETCH_VERSION,
        })),
    }
}

/// Combine per-URL `ToolOutput`s into a single bulk response.
fn combine_outputs(results: Vec<(String, ToolOutput)>) -> ToolOutput {
    let count = results.len();
    let successful = results
        .iter()
        .filter(|(_, output)| {
            output
                .metadata
                .as_ref()
                .and_then(|m| m.get("content_ok"))
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false)
        })
        .count();
    let content_ok = successful > 0;

    let mut parts = Vec::with_capacity(results.len() + 1);
    parts.push(format!(
        "mf_fetch: bulk fetch completed\nTotal URLs: {count}\nSuccessful: {successful}\nContent OK: {content_ok}\n"
    ));

    let mut result_metadata = Vec::with_capacity(results.len());
    for (_, output) in &results {
        parts.push(output.content.clone());
        result_metadata.push(output.metadata.clone().unwrap_or(Value::Null));
    }

    let urls: Vec<String> = results.iter().map(|(url, _)| url.clone()).collect();

    let content = parts.join("\n\n---\n\n");
    let metadata = json!({
        "bulk": true,
        "urls": urls,
        "count": count,
        "successful": successful,
        "content_ok": content_ok,
        "version": MASTERFETCH_VERSION,
        "results": result_metadata,
    });

    ToolOutput {
        content,
        metadata: Some(metadata),
    }
}

/// Build a `ToolOutput` when the shared HTTP client cannot be constructed for
/// a bulk request.
fn bulk_client_error_output(urls: &[String], error: &str) -> ToolOutput {
    ToolOutput {
        content: format!(
            "mf_fetch: bulk fetch failed to initialise HTTP client.\nURLs: {urls}\nError: {error}\n\nnext_action: retry or check the build environment.",
            urls = urls.join(", "),
        ),
        metadata: Some(json!({
            "bulk": true,
            "urls": urls,
            "count": urls.len(),
            "successful": 0,
            "content_ok": false,
            "next_action": "retry or check the build environment",
            "fetcher_used": "none",
            "error": error,
            "version": MASTERFETCH_VERSION,
            "results": [],
        })),
    }
}

/// Open the content cache for this tool invocation.
///
/// Tries to use a persistent `SQLite` cache under `.codemason/` in the working
/// directory. If that fails (e.g. in tests or ephemeral contexts), falls back
/// to an in-memory cache.
async fn open_cache(ctx: &ToolContext) -> Result<ContentCache> {
    let working_dir = &ctx.working_dir;
    let cache_path: PathBuf = working_dir.join(".codemason").join(CACHE_FILE_NAME);

    if let Some(parent) = cache_path.parent() {
        if let Err(e) = tokio::fs::create_dir_all(parent).await {
            tracing::warn!(error = %e, "mf_fetch: failed to create cache directory; using in-memory cache");
            return in_memory_cache();
        }
    }

    match ContentCache::open(&cache_path) {
        Ok(cache) => Ok(cache),
        Err(e) => {
            tracing::warn!(error = %e, path = %cache_path.display(), "mf_fetch: failed to open persistent cache; using in-memory cache");
            in_memory_cache()
        }
    }
}

/// Build the in-memory fallback cache. A failure to open even an in-memory
/// SQLite database is propagated rather than panicked, so a broken environment
/// surfaces as a tool error.
fn in_memory_cache() -> Result<ContentCache> {
    ContentCache::open_in_memory()
        .map_err(|e| anyhow::anyhow!("opening in-memory content cache: {e}"))
}

/// The content of the cache entry of a page that was read under site rules.
#[derive(Serialize, Deserialize)]
struct VisitedPage {
    /// The addresses requested, all of which the rules must allow when the entry
    /// is used: they can differ from those the page was read under.
    way: Vec<String>,
    /// The start of the page's HTML, for [`SiteVisit::html`].
    head: String,
    /// The text of the page.
    text: String,
}

/// Look up a cached entry in a blocking-safe way.
async fn check_cache(
    cache: &ContentCache,
    key: &CacheKey,
) -> anyhow::Result<Option<crate::masterfetch::cache::CachedEntry>> {
    let cache = cache.clone();
    let key = key.clone();
    tokio::task::spawn_blocking(move || cache.get_cached(&key))
        .await
        .map_err(|e| anyhow::anyhow!("cache lookup task panicked: {e}"))?
}

/// Build a `ToolOutput` for a cache hit.
fn cached_output(
    entry: &crate::masterfetch::cache::CachedEntry,
    url: &str,
    duration_ms: u64,
    include_links: bool,
) -> ToolOutput {
    // Restore structured page metadata from the cache entry. The nested
    // `metadata` object carries author/title/date so research outputs
    // keep those fields on cache hits.
    let restored_metadata = entry
        .metadata
        .as_ref()
        .map(|m| serde_json::to_value(m).unwrap_or(Value::Null))
        .unwrap_or(Value::Null);
    let restored_title = entry
        .metadata
        .as_ref()
        .and_then(|m| m.title.as_deref())
        .filter(|t| !t.is_empty());
    let document = document_page_type(&entry.content_type);
    let restored_page_type = document
        .or_else(|| entry.metadata.as_ref()?.og_type.as_deref())
        .or_else(|| {
            // Best-guess page type from the stored content_type so PDF/YouTube
            // cache hits still report the right media kind.
            let ct = entry.content_type.to_ascii_lowercase();
            if ct.contains("pdf") {
                Some("pdf")
            } else if url.contains("youtube.com") || url.contains("youtu.be") {
                Some("youtube")
            } else {
                None
            }
        })
        .unwrap_or("unknown");
    let restored_detected_language = entry
        .metadata
        .as_ref()
        .and_then(|m| m.detected_language.as_deref())
        .filter(|l| !l.is_empty());

    let mut metadata = json!({
        "url": url,
        "status": entry.status_code,
        "content_ok": entry.content_ok,
        "page_type": restored_page_type,
        "source_type": "unknown",
        "is_official": false,
        "content_age_days": -1,
        "is_stale": false,
        "next_action": "served from cache",
        "summary": restored_title.unwrap_or("served from masterfetch content cache"),
        "fetcher_used": "cache",
        // The extraction method is recorded at insert time; entries cached
        // before this signal existed report `"readability"` so downstream
        // consumers (the research web-gather phase) can still distinguish
        // readability-extracted pages from fallback extractions.
        "extraction_method": entry.extraction_method.as_deref().unwrap_or("readability"),
        "is_truncated": false,
        "next_offset": 0,
        "total_size_bytes": entry.content.len(),
        "total_extracted_chars": entry.content.chars().count(),
        "duration_ms": duration_ms,
        "cached": true,
        "detected_language": restored_detected_language,
        "metadata": restored_metadata,
        "version": MASTERFETCH_VERSION,
    });

    if document.is_some() {
        metadata["content_type"] = json!(entry.content_type);
    }
    if include_links && let Some(obj) = metadata.as_object_mut() {
        obj.insert("links".to_string(), json!({}));
    }

    ToolOutput {
        content: format!(
            "mf_fetch: {url}\nStatus: {status}\nContent type: {content_type}\nFetcher: cache\n\n{content}",
            status = entry.status_code,
            content_type = entry.content_type,
            content = entry.content,
        ),
        metadata: Some(metadata),
    }
}
/// Build a `ToolOutput` when SSRF validation blocks the URL.
fn security_blocked_output(url: &str, error: &str) -> ToolOutput {
    ToolOutput {
        content: format!(
            "mf_fetch: URL rejected by SSRF security check.\nURL: {url}\nError: {error}\n\nnext_action: use a different, public URL."
        ),
        metadata: Some(json!({
            "url": url,
            "status": 0,
            "content_ok": false,
            "page_type": "unknown",
            "next_action": "use a different, public URL",
            "fetcher_used": "none",
            "is_truncated": false,
            "next_offset": 0,
            "error": error,
            "version": MASTERFETCH_VERSION,
        })),
    }
}

/// Build a `ToolOutput` when robots.txt disallows the URL.
fn robots_blocked_output(url: &str) -> ToolOutput {
    ToolOutput {
        content: format!(
            "mf_fetch: robots.txt disallows fetching this URL.\nURL: {url}\n\nnext_action: set respect_robots=false or choose a different URL."
        ),
        metadata: Some(json!({
            "url": url,
            "status": 0,
            "content_ok": false,
            "page_type": "unknown",
            "next_action": "set respect_robots=false or choose a different URL",
            "fetcher_used": "none",
            "is_truncated": false,
            "next_offset": 0,
            "error": "robots.txt disallowed",
            "version": MASTERFETCH_VERSION,
        })),
    }
}

/// Build a `ToolOutput` for a CSS selector parse error.
fn selector_error_output(url: &str, error: &str) -> ToolOutput {
    ToolOutput {
        content: format!(
            "mf_fetch: invalid CSS selector.\nURL: {url}\nError: {error}\n\nnext_action: correct or remove the css_selector parameter."
        ),
        metadata: Some(json!({
            "url": url,
            "status": 0,
            "content_ok": false,
            "page_type": "unknown",
            "next_action": "correct or remove the css_selector parameter",
            "fetcher_used": "none",
            "is_truncated": false,
            "next_offset": 0,
            "error": error,
            "version": MASTERFETCH_VERSION,
        })),
    }
}

/// Build a `ToolOutput` for an HTTP or body-read failure.
fn fetch_error_output(url: &str, status: u16, error: &str) -> ToolOutput {
    ToolOutput {
        content: format!(
            "mf_fetch: request failed.\nURL: {url}\nStatus: {status}\nError: {error}\n\nnext_action: retry, check connectivity, or try a different URL."
        ),
        metadata: Some(json!({
            "url": url,
            "status": status,
            "content_ok": false,
            "page_type": "unknown",
            "next_action": "retry, check connectivity, or try a different URL",
            "fetcher_used": "none",
            "is_truncated": false,
            "next_offset": 0,
            "error": error,
            "version": MASTERFETCH_VERSION,
        })),
    }
}
