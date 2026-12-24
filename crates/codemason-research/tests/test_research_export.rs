//! Tests for `/research export` ([`codemason_research::export`]): the block
//! model, each renderer, the source-table reader and the end-to-end export of
//! a fixture item.

use std::io::Read as _;
use std::path::Path;

use codemason_research::ResearchManager;
use codemason_research::export::{
    Block, ExportFormat, ExportWhich, Reference, cited_references, export_item, markdown_blocks,
    parse_references, render_bibtex, render_docx, render_html, render_ris,
};

const REPORT: &str = "---
name: exp
title: \"Export Fixture\"
topic: \"export fixture topic\"
status: complete
created: 2025-03-01T10:00:00+00:00
modified: 2025-03-01T10:00:00+00:00
sources: 2
---

# Export Fixture

## Executive Summary

Vector indexes keep latency flat [#2]. <script>alert(1)</script>

- first point
- second point with [a link](https://example.com/a)

## References Index

| # | Type | Media | Language | Path/URL | Title | Author | Published | Relevance | Search tool | Engine | Captured |
|---|------|-------|----------|----------|-------|--------|-----------|-----------|-------------|--------|----------|
| 1 | web | text/html | en | https://one.example/a_b | First & Best | - | - | High | mf_search | exa | 2025-03-01T10:00:00+00:00 |
| 2 | web | text/html | en | https://two.example/x | Second | [Ada Lovelace] | 2024-06-01 | High | mf_search | exa | 2025-03-01T10:00:00+00:00 |
";

fn body() -> String {
    codemason_research::ResearchIo::split_frontmatter(REPORT).1
}

#[test]
fn test_research_export_format_parse_and_extension() {
    assert_eq!(ExportFormat::parse("PDF"), Some(ExportFormat::Pdf));
    assert_eq!(ExportFormat::parse("bib"), Some(ExportFormat::Bibtex));
    assert_eq!(ExportFormat::parse("bibtex"), Some(ExportFormat::Bibtex));
    assert_eq!(ExportFormat::parse("odt"), None);
    let exts: Vec<&str> = ExportFormat::ALL.iter().map(|f| f.extension()).collect();
    assert_eq!(exts, ["pdf", "docx", "html", "bib", "ris"]);
}

#[test]
fn test_research_export_blocks_cover_headings_lists_and_tables() {
    let blocks = markdown_blocks(&body());
    assert_eq!(blocks[0], Block::Heading(1, "Export Fixture".into()));
    assert!(blocks.contains(&Block::ListItem(0, "first point".into())));
    assert!(
        blocks.contains(&Block::ListItem(
            0,
            "second point with a link (https://example.com/a)".into()
        )),
        "a link keeps its URL in print: {blocks:?}"
    );
    let tables = blocks
        .iter()
        .filter(|b| matches!(b, Block::Table(..)))
        .count();
    assert_eq!(tables, 1);
}

#[test]
fn test_research_export_html_escapes_raw_markup() {
    let html = render_html("T <x>", &body());
    assert!(html.starts_with("<!DOCTYPE html>"));
    assert!(html.contains("<title>T &lt;x&gt;</title>"));
    assert!(!html.contains("<script>"), "raw HTML must not pass through");
    assert!(html.contains("&lt;script&gt;"));
    assert!(html.contains("<table>"));
}

/// The page opens in a browser, so only an address that a report can mean stays
/// a link. The words stay in any case.
#[test]
fn test_research_export_html_links_only_to_web_mail_and_its_own_files() {
    for address in [
        "https://example.com/a",
        "HTTP://example.com/a",
        "mailto:ada@example.com",
        "#sources",
        "REPORT-2026-12-01.md",
        "sources/one.md?x=a:b#c:d",
        "../notes.md",
        "",
    ] {
        let html = render_html("T", &format!("[words]({address}) after"));
        assert!(
            html.contains(&format!("<a href=\"{address}\">words</a> after")),
            "{address}: {html}"
        );
    }
    let html = render_html("T", "<ada@example.com> and <https://example.com/a>");
    assert!(html.contains("href=\"mailto:ada@example.com\""), "{html}");
    assert!(html.contains("href=\"https://example.com/a\""), "{html}");
    for address in [
        "javascript:alert(1)",
        "JaVaScRiPt:alert(1)",
        "java&#115;cript:alert(1)",
        "javascript&colon;alert(1)",
        "&#x6A;avascript:alert(1)",
        "java&#9;script:alert(1)",
        "java&#10;script:alert(1)",
        "&#1;javascript:alert(1)",
        "&#32;javascript:alert(1)",
        "javascript\\:alert(1)",
        "< javascript:alert(1)>",
        "vbscript:x",
        "data:text/html;base64,PHA+",
        "file:///etc/passwd",
        "FILE:/etc/passwd",
        "ftp://example.com/a",
        "C:\\\\notes.txt",
        "/etc/passwd",
        "//example.com/a",
        "/&#9;/example.com/a",
        "\\\\\\\\server\\\\share",
    ] {
        for text in [
            format!("[**words** here]({address}) after"),
            format!("[**words** here][r] after\n\n[r]: {address}"),
        ] {
            let html = render_html("T", &text);
            assert!(!html.contains("href"), "{address}: {html}");
            assert!(
                html.contains("<strong>words</strong> here after"),
                "{address}: {html}"
            );
        }
        let html = render_html("T", &format!("![a *chart*]({address}) after"));
        assert!(!html.contains("<img"), "{address}: {html}");
        assert!(html.contains("a <em>chart</em> after"), "{address}: {html}");
    }
    // A link around a picture: each is judged by its own address.
    let html = render_html(
        "T",
        "[![c](https://example.com/c.png)](javascript:x) [w](a.md)",
    );
    assert!(
        html.contains("<img src=\"https://example.com/c.png\""),
        "{html}"
    );
    assert_eq!(html.matches("<a ").count(), 1, "{html}");
    assert_eq!(html.matches("</a>").count(), 1, "{html}");
    let html = render_html("T", "<javascript:alert(1)>");
    assert!(!html.contains("href"), "{html}");
    // Word and PDF files show the address as words and have no links.
    let blocks = markdown_blocks("[words](javascript:alert(1))");
    let bytes = render_docx("T", &blocks).expect("docx renders");
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("a zip archive");
    for part in ["word/document.xml", "word/_rels/document.xml.rels"] {
        let mut xml = String::new();
        let mut file = zip.by_name(part).expect(part);
        file.read_to_string(&mut xml).expect("utf-8");
        assert!(!xml.contains("hyperlink"), "{part}: {xml}");
    }
}

#[test]
fn test_research_export_docx_is_a_valid_package() {
    let blocks = markdown_blocks(&body());
    let bytes = render_docx("Export Fixture", &blocks).expect("docx renders");
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("a zip archive");
    for part in [
        "[Content_Types].xml",
        "_rels/.rels",
        "word/document.xml",
        "word/styles.xml",
    ] {
        assert!(zip.by_name(part).is_ok(), "missing {part}");
    }
    let mut doc = String::new();
    zip.by_name("word/document.xml")
        .expect("document part")
        .read_to_string(&mut doc)
        .expect("utf-8");
    // Title + two H2 headings; the H1 equal to the title is not repeated.
    assert_eq!(doc.matches(r#"w:val="Title""#).count(), 1);
    assert_eq!(doc.matches(r#"w:val="Heading2""#).count(), 2);
    assert!(doc.contains("First &amp; Best"), "text is XML-escaped");
    assert!(doc.contains("<w:tbl>"));
}

#[test]
fn test_research_export_reads_the_reference_table() {
    let refs = parse_references(&body());
    assert_eq!(refs.len(), 2);
    assert_eq!(refs[0].number, 1);
    assert_eq!(refs[0].location, "https://one.example/a_b");
    assert_eq!(refs[0].author, None, "a '-' cell reads as absent");
    assert_eq!(refs[1].author.as_deref(), Some("Ada Lovelace"));
    assert_eq!(refs[1].published.as_deref(), Some("2024-06-01"));
}

#[test]
fn test_research_export_lists_only_cited_references() {
    let refs = parse_references(&body());
    let cited = cited_references(&body(), refs.clone());
    assert_eq!(
        cited.iter().map(|r| r.number).collect::<Vec<_>>(),
        [2],
        "only [#2] is cited"
    );
    let all = cited_references("no citations here", refs);
    assert_eq!(all.len(), 2, "uncited report lists every source");
}

#[test]
fn test_research_export_bibtex_and_ris_entries() {
    let refs: Vec<Reference> = parse_references(&body());
    let bib = render_bibtex(&refs);
    assert_eq!(bib.matches("@online{").count(), 2);
    assert!(bib.contains("title = {First \\& Best}"));
    assert!(
        bib.contains("url = {https://one.example/a_b}"),
        "URLs are not escaped: {bib}"
    );
    assert!(bib.contains("year = {2024}"));
    assert!(bib.contains("urldate = {2025-03-01}"));
    let ris = render_ris(&refs);
    assert_eq!(ris.matches("TY  - ELEC").count(), 2);
    assert_eq!(ris.matches("ER  - ").count(), 2);
    assert!(ris.contains("AU  - Ada Lovelace"));
}

fn fixture(root: &Path) {
    let dir = root.join("exp");
    std::fs::create_dir_all(&dir).expect("item dir");
    std::fs::write(dir.join("RESEARCH-2025-03-01.md"), REPORT).expect("report");
}

#[tokio::test]
async fn test_research_export_writes_every_format() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    let root = tmp.path().join("research");
    fixture(&root);
    let manager = ResearchManager::new(&root);
    for format in ExportFormat::ALL {
        let path = export_item(&manager, "exp", format, ExportWhich::Report)
            .await
            .unwrap_or_else(|e| panic!("{format} export failed: {e}"));
        assert_eq!(
            path,
            root.join("exp")
                .join("export")
                .join(format!("RESEARCH-2025-03-01.{}", format.extension()))
        );
        let bytes = std::fs::read(&path).expect("written");
        assert!(!bytes.is_empty(), "{format} is empty");
        if format == ExportFormat::Pdf {
            assert!(bytes.starts_with(b"%PDF"), "PDF magic");
        }
        if format == ExportFormat::Bibtex {
            let text = String::from_utf8(bytes).expect("utf-8");
            assert_eq!(text.matches("@online{").count(), 1, "only the cited source");
        }
    }
}

#[tokio::test]
async fn test_research_export_unknown_item_is_an_error() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    let manager = ResearchManager::new(tmp.path().join("research"));
    assert!(
        export_item(&manager, "missing", ExportFormat::Html, ExportWhich::Report)
            .await
            .is_err()
    );
}

#[test]
fn test_research_export_verb_parses() {
    use codemason_research::cli::ResearchCliCommand;
    assert_eq!(
        ResearchCliCommand::parse("export exp --format docx"),
        ResearchCliCommand::Export {
            name: "exp".into(),
            format: ExportFormat::Docx,
            update: false
        }
    );
    assert_eq!(
        ResearchCliCommand::parse("export exp"),
        ResearchCliCommand::Export {
            name: "exp".into(),
            format: ExportFormat::Pdf,
            update: false
        },
        "pdf is the default"
    );
    assert!(matches!(
        ResearchCliCommand::parse("export exp --format odt"),
        ResearchCliCommand::Invalid(m) if m.contains("--format odt")
    ));
    assert!(matches!(
        ResearchCliCommand::parse("export"),
        ResearchCliCommand::Invalid(m) if m.contains("export")
    ));
}

/// A list of sources without a source is no file.
#[tokio::test]
async fn test_research_export_without_sources_says_so() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    let root = tmp.path().join("research");
    fixture(&root);
    let manager = ResearchManager::new(&root);
    let report = REPORT.split("## References Index").next().expect("text");
    let none = codemason_research::ResearchIo::render_references_index_table(
        &[],
        chrono::Utc::now(),
        false,
    );
    for body in [report.to_string(), format!("{report}\n{none}")] {
        std::fs::write(root.join("exp/RESEARCH-2025-03-01.md"), body).expect("report");
        for format in [ExportFormat::Bibtex, ExportFormat::Ris] {
            let error = export_item(&manager, "exp", format, ExportWhich::Report)
                .await
                .expect_err("nothing to list");
            assert_eq!(
                error.to_string(),
                "RESEARCH-2025-03-01.md has no list of sources to export"
            );
        }
    }
    assert!(!root.join("exp/export").exists());
    export_item(&manager, "exp", ExportFormat::Html, ExportWhich::Report)
        .await
        .expect("a page needs no sources");
}
