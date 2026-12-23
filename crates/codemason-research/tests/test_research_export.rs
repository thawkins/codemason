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
