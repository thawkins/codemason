//! Tests for `extract` (gap G7): per-source extraction with quote
//! verification, the written CSV/markdown/JSON, re-runs and suggestions.

use std::path::Path;

use codemason_research::ask::{AskModel, AskReply};
use codemason_research::extract::{
    ExtractColumn, ExtractError, export_csv, extract, load_table, quote_found, render_csv,
    suggest_columns,
};

/// Write `sources/web-NN.md` for each `(title, body)`, numbered from 1.
fn fixture(root: &Path, name: &str, sources: &[(&str, &str)]) {
    let dir = root.join(name).join("sources");
    std::fs::create_dir_all(&dir).expect("sources dir");
    for (i, (title, body)) in sources.iter().enumerate() {
        let n = i + 1;
        std::fs::write(
            dir.join(format!("web-{n:02}.md")),
            format!(
                "# Web source\n\n- URL: https://site{n}.example/page\n- Title: {title}\n\n\
                 ```text\n{body}\n```\n"
            ),
        )
        .expect("source");
    }
}

/// A model that answers from the document: the source titled "Real" gets a
/// quote copied from it, every other source an invented one.
struct StubModel;

#[async_trait::async_trait]
impl AskModel for StubModel {
    async fn complete(&self, _system: &str, prompt: &str) -> anyhow::Result<String> {
        assert!(
            prompt.contains("\"Sample size\": How many people"),
            "{prompt}"
        );
        if prompt.contains("Document: Real") {
            Ok(
                r#"Here: {"Sample size": {"value": "120", "quote": "enrolled  120 PATIENTS"}}"#
                    .to_string(),
            )
        } else {
            Ok(
                r#"{"Sample size": {"value": "500", "quote": "a cohort of 500 adults"}}"#
                    .to_string(),
            )
        }
    }
}

fn columns() -> Vec<ExtractColumn> {
    vec![ExtractColumn::parse("Sample size: How many people were studied?").expect("column")]
}

#[tokio::test]
async fn test_research_extract_verifies_quotes_and_writes_the_table() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    let root = tmp.path();
    fixture(
        root,
        "trial",
        &[
            ("Real", "The trial enrolled 120 patients over two years."),
            ("Other", "A review of earlier work, with no numbers."),
        ],
    );
    let (table, csv) = extract(root, "trial", columns(), &StubModel, &|_, _| {})
        .await
        .expect("extract");
    assert_eq!(table.rows.len(), 2, "one row per source");
    assert_eq!(table.rows[0].cells[0].value, "120");
    assert!(
        table.rows[0].cells[0].verified,
        "the quote is in the source"
    );
    assert_eq!(table.rows[1].cells[0].value, "500", "kept, not dropped");
    assert!(!table.rows[1].cells[0].verified, "an invented quote");
    assert_eq!(table.unverified(), 1);
    let text = std::fs::read_to_string(&csv).expect("csv");
    assert_eq!(
        text.lines().count(),
        3,
        "a header and one line per source: {text}"
    );
    assert!(text.starts_with("source,title,url,Sample size\n"), "{text}");
    let md = std::fs::read_to_string(csv.with_extension("md")).expect("md");
    assert!(md.contains("| [#2] Other | 500 (unverified) |"), "{md}");
    assert_eq!(
        load_table(root, "trial").expect("load").expect("saved"),
        table
    );
}

#[tokio::test]
async fn test_research_extract_rerun_reuses_saved_columns() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    let root = tmp.path();
    fixture(root, "trial", &[("Real", "It enrolled 120 patients.")]);
    assert!(matches!(
        extract(root, "trial", Vec::new(), &StubModel, &|_, _| {}).await,
        Err(ExtractError::NoColumns)
    ));
    extract(root, "trial", columns(), &StubModel, &|_, _| {})
        .await
        .expect("first");
    let seen = std::sync::Mutex::new(Vec::new());
    let (table, _) = extract(root, "trial", Vec::new(), &StubModel, &|done, total| {
        seen.lock().expect("lock").push((done, total));
    })
    .await
    .expect("rerun");
    assert_eq!(table.columns, columns());
    assert_eq!(*seen.lock().expect("lock"), [(0, 1), (1, 1)]);
}

#[test]
fn test_research_extract_helpers() {
    assert!(quote_found(
        "\"Enrolled 120\npatients\"",
        "The trial enrolled 120 patients."
    ));
    assert!(!quote_found("", "anything"));
    assert_eq!(
        ExtractColumn::parse("Dose"),
        Some(ExtractColumn {
            name: "Dose".to_string(),
            instruction: "Dose".to_string()
        })
    );
    assert_eq!(ExtractColumn::parse(" : x"), None);
    let table = codemason_research::extract::ExtractTable {
        columns: columns(),
        rows: vec![codemason_research::extract::TableRow {
            source: 1,
            title: "A, \"quoted\" title".to_string(),
            url: "https://a.example".to_string(),
            cells: vec![codemason_research::extract::TableCell::default()],
            error: None,
        }],
        extracted_at: None,
    };
    assert!(render_csv(&table).contains("1,\"A, \"\"quoted\"\" title\",https://a.example,\n"));

    let tmp = crate::test_temp_dir().expect("temp dir");
    let dir = tmp.path().join("trial");
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::write(
        dir.join("RESEARCH-2025-01-01.md"),
        "# T\n\n## Executive Summary\n\n## 1. Efficacy\n\n## Adverse events\n\n## Sources\n",
    )
    .expect("report");
    let names: Vec<String> = suggest_columns(tmp.path(), "trial")
        .into_iter()
        .map(|c| c.name)
        .collect();
    assert_eq!(names, ["Efficacy", "Adverse events"]);
}

/// Gap G7: `export_csv` refuses an item with no table, and writes a saved
/// table under the item's `export/` folder.
#[tokio::test]
async fn test_research_extract_export_csv() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    let root = tmp.path();
    fixture(root, "trial", &[("Real", "It enrolled 120 patients.")]);
    assert!(matches!(
        export_csv(root, "trial"),
        Err(ExtractError::NoTable(_))
    ));
    extract(root, "trial", columns(), &StubModel, &|_, _| {})
        .await
        .expect("extract");
    let path = export_csv(root, "trial").expect("export");
    assert_eq!(path.parent(), Some(root.join("trial/export").as_path()));
    let table = load_table(root, "trial").expect("load").expect("table");
    assert_eq!(
        std::fs::read_to_string(&path).expect("csv"),
        render_csv(&table)
    );
}

/// PR 263 review: a field a spreadsheet would run as a formula is written as
/// text, while plain numbers are left alone.
#[test]
fn test_research_extract_csv_neutralises_formulas() {
    let table = codemason_research::extract::ExtractTable {
        columns: vec![ExtractColumn {
            name: "=HYPERLINK(\"x\")".to_string(),
            instruction: "x".to_string(),
        }],
        rows: vec![codemason_research::extract::TableRow {
            source: 1,
            title: "@SUM(A1)".to_string(),
            url: "https://a.example".to_string(),
            cells: vec![codemason_research::extract::TableCell {
                value: "-5".to_string(),
                quote: String::new(),
                verified: false,
            }],
            error: None,
        }],
        extracted_at: None,
    };
    let csv = render_csv(&table);
    assert!(
        csv.starts_with("source,title,url,\"'=HYPERLINK(\"\"x\"\")\"\n"),
        "{csv}"
    );
    assert!(csv.contains("1,'@SUM(A1),https://a.example,-5"), "{csv}");
}

/// Answers with a whole table, but says that the reply was cut off.
struct CutModel;

#[async_trait::async_trait]
impl AskModel for CutModel {
    async fn complete(&self, system: &str, prompt: &str) -> anyhow::Result<String> {
        StubModel.complete(system, prompt).await
    }

    async fn reply(&self, system: &str, prompt: &str) -> anyhow::Result<AskReply> {
        Ok(AskReply {
            text: self.complete(system, prompt).await?,
            cut_off: true,
        })
    }
}

#[tokio::test]
async fn test_research_extract_reports_a_cut_off_reply_as_an_error() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    let source = ("Real", "The trial enrolled 120 patients over two years.");
    fixture(tmp.path(), "trial", &[source]);
    let (table, _csv) = extract(tmp.path(), "trial", columns(), &CutModel, &|_, _| {})
        .await
        .expect("extract");
    let error = table.rows[0].error.as_deref().expect("an error");
    assert!(error.contains("cut off"), "{error}");
    assert_eq!(table.rows[0].cells[0].value, "");
}
