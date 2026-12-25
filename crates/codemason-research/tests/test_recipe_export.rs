//! Exporting a tracker's newsletter, and reading its counts.

use std::io::Read as _;
use std::path::{Path, PathBuf};

use codemason_research::cli::ResearchCliCommand;
use codemason_research::recipe::Evidence;
use codemason_research::recipe::track::{
    Changes, Edition, Extras, Newsletter, TrackItem, UpdateCounts, newest_update,
    read_update_counts, render_update,
};
use codemason_research::{
    ExportError, ExportFormat, ExportWhich, ResearchManager, ResearchName, export_item,
};
use serde_json::json;

const REPORT: &str = "---\nname: models\ntitle: Tracker title\ntopic: AI models\nstatus: complete\n\
    created: 2026-12-22T09:00:00Z\nmodified: 2026-12-22T09:00:00Z\n---\n\n## Items\n\nA report [#1].\n\n\
    ## References Index\n\n| # | Type | Path/URL | Title | Published |\n|---|---|---|---|---|\n\
    | 1 | web | https://report.example/a | Page of the report | - |\n";

const COMPANION: &str = "# Corpa\n\n## Sources Reference\n\n| # | Type | Path/URL | Title |\n\
    |---|---|---|---|\n| 1 | web | https://companion.example/a | Page of the companion |\n";

fn edition(text: &str) -> Edition {
    text.parse().unwrap()
}

/// An item `models` with a report and its companion.
struct Item(tempfile::TempDir);

impl Item {
    fn new() -> Self {
        let item = Self(crate::test_temp_dir().expect("temp dir"));
        std::fs::create_dir_all(item.dir()).unwrap();
        item.write("RESEARCH-2026-12-22.md", REPORT);
        item.write("CORPA-2026-12-22.md", COMPANION);
        item
    }

    fn dir(&self) -> PathBuf {
        self.0.path().join("models")
    }

    fn write(&self, file: &str, text: &str) -> PathBuf {
        let path = self.dir().join(file);
        std::fs::write(&path, text).unwrap();
        path
    }

    /// The newsletter of `to`, with one added item for each of `added`.
    fn newsletter(&self, to: &str, added: &[&str]) -> PathBuf {
        let added = added.iter().map(|title| tracked(title)).collect();
        let changes = Changes {
            added,
            ..Changes::default()
        };
        let (from, to) = (edition("2026-12-14"), edition(to));
        let words = Newsletter::plain("AI models");
        let extras = Extras::default();
        let text = render_update("AI models", &from, &to, &words, &changes, None, &extras);
        self.write(&format!("UPDATE-{to}.md"), &text)
    }

    /// [`Item::newsletter`] with the snapshot that finishes its edition.
    fn finished(&self, to: &str, added: &[&str]) -> PathBuf {
        self.write(&format!("SNAPSHOT-{to}.json"), "{}");
        self.newsletter(to, added)
    }

    async fn export(
        &self,
        format: ExportFormat,
        which: ExportWhich,
    ) -> Result<PathBuf, ExportError> {
        let manager = ResearchManager::new(self.0.path());
        export_item(&manager, "models", format, which).await
    }

    fn newest(&self) -> Option<PathBuf> {
        newest_update(self.0.path(), &ResearchName::try_new("models").unwrap())
    }
}

fn tracked(title: &str) -> TrackItem {
    let evidence = Evidence {
        value: title.into(),
        quote: format!("{title} is out"),
        url: format!("https://news.example/{title}"),
        title: format!("Page of {title}"),
        site: "news.example".into(),
        published: Some("2026-12-20".into()),
    };
    serde_json::from_value(json!({
        "id": title,
        "title": title,
        "ended": false,
        "evidence": [evidence],
        "first_seen": "2026-12-22",
        "last_confirmed": "2026-12-22",
        "misses": 0,
    }))
    .unwrap()
}

fn name_of(path: &Path) -> &str {
    path.file_name().unwrap().to_str().unwrap()
}

fn newest() -> ExportWhich {
    ExportWhich::Update { edition: None }
}

fn named(text: &str) -> ExportWhich {
    ExportWhich::Update {
        edition: Some(edition(text)),
    }
}

#[tokio::test]
async fn test_export_update_uses_the_newest_edition() {
    let item = Item::new();
    let report = item.export(ExportFormat::Html, ExportWhich::Report).await;
    let report = report.expect("the report");
    let before = std::fs::read(&report).unwrap();
    item.finished("2026-12-21", &["Old"]);
    item.finished("2026-12-22-9", &["Ninth"]);
    let tenth = item.finished("2026-12-22-10", &["Tenth"]);
    item.write("UPDATE-notes.md", "Mine.");
    item.write("UPDATE-zzz.md", "Mine.");
    assert_eq!(item.newest(), Some(tenth));

    let path = item.export(ExportFormat::Html, newest()).await.unwrap();
    assert_eq!(name_of(&path), "UPDATE-2026-12-22-10.html");
    let html = std::fs::read_to_string(&path).unwrap();
    assert!(html.contains("Tenth") && !html.contains("Ninth"), "{html}");
    assert_eq!(std::fs::read(&report).unwrap(), before, "the report's own");
}

#[tokio::test]
async fn test_export_update_on_a_report_says_it_has_no_newsletter() {
    let item = Item::new();
    let error = item.export(ExportFormat::Pdf, newest()).await.unwrap_err();
    let said = error.to_string();
    assert!(said.contains("'models' has no newsletter"), "{said}");
    assert!(said.contains("only a tracker"), "{said}");
    assert!(!item.dir().join("export").exists());
}

/// A run that was killed before its snapshot leaves a newsletter behind.
#[tokio::test]
async fn test_a_newsletter_without_its_snapshot_is_not_offered() {
    let item = Item::new();
    item.newsletter("2026-12-23", &["Left over"]);
    assert_eq!(item.newest(), None);
    let first = item.finished("2026-12-22", &["Good"]);
    assert_eq!(item.newest(), Some(first));
    let path = item.export(ExportFormat::Html, newest()).await.unwrap();
    assert_eq!(name_of(&path), "UPDATE-2026-12-22.html");
    let error = item.export(ExportFormat::Html, named("2026-12-23")).await;
    let said = error.unwrap_err().to_string();
    assert!(
        said.contains("no finished newsletter of edition 2026-12-23"),
        "{said}"
    );
}

#[tokio::test]
async fn test_export_update_takes_an_edition_by_name() {
    let item = Item::new();
    item.finished("2026-12-22", &["First"]);
    item.finished("2026-12-22-2", &["Second"]);
    let path = item.export(ExportFormat::Html, named("2026-12-22")).await;
    let path = path.unwrap();
    assert_eq!(name_of(&path), "UPDATE-2026-12-22.html");
    let html = std::fs::read_to_string(&path).unwrap();
    assert!(html.contains("First") && !html.contains("Second"), "{html}");
    let error = item.export(ExportFormat::Html, named("2026-12-22-3")).await;
    let said = error.unwrap_err().to_string();
    assert!(said.contains("2026-12-22-3"), "{said}");
}

#[tokio::test]
async fn test_exported_newsletter_shows_its_title_and_no_frontmatter() {
    const TITLE: &str = "14 to 22 December 2026";
    let item = Item::new();
    item.finished("2026-12-22", &["Fresh"]);
    let html = item.export(ExportFormat::Html, newest()).await.unwrap();
    let html = std::fs::read_to_string(html).unwrap();
    let docx = item.export(ExportFormat::Docx, newest()).await.unwrap();
    let mut package = zip::ZipArchive::new(std::fs::File::open(docx).unwrap()).unwrap();
    let mut docx = String::new();
    let mut document = package.by_name("word/document.xml").unwrap();
    document.read_to_string(&mut docx).unwrap();
    for text in [&html, &docx] {
        assert!(text.contains("Fresh"), "{text}");
        for hidden in ["counts:", "previous:", "edition:", "Tracker title"] {
            assert!(!text.contains(hidden), "{hidden}: {text}");
        }
    }
    let head = html.split("</title>").next().unwrap();
    assert!(head.contains(TITLE), "{head}");
    assert_eq!(docx.matches(TITLE).count(), 1, "the title once: {docx}");
    let pdf = item.export(ExportFormat::Pdf, newest()).await.unwrap();
    assert!(std::fs::read(pdf).unwrap().starts_with(b"%PDF"));
}

#[tokio::test]
async fn test_exported_newsletter_has_its_own_references() {
    let item = Item::new();
    item.finished("2026-12-21", &["One", "Two"]);
    item.finished("2026-12-22", &[]);
    for (format, label) in [(ExportFormat::Bibtex, "url = "), (ExportFormat::Ris, "UR ")] {
        let path = item.export(format, named("2026-12-21")).await.unwrap();
        let text = std::fs::read_to_string(path).unwrap();
        assert_eq!(text.matches(label).count(), 2, "{text}");
        assert!(text.contains("https://news.example/Two"), "{text}");
        // One that cites nothing does not take the pages of the report.
        let error = item.export(format, newest()).await.unwrap_err();
        let said = "UPDATE-2026-12-22.md has no list of sources to export";
        assert_eq!(error.to_string(), said);
        let file = format!("export/UPDATE-2026-12-22.{}", format.extension());
        assert!(!item.dir().join(file).exists());
    }
}

/// The report `heading` that cites its source 1, as an older run wrote it.
fn older(title: &str, heading: &str, text: &str) -> String {
    format!(
        "---\nname: models\n{title}topic: AI models\nstatus: complete\n\
         created: 2026-12-01T09:00:00Z\nmodified: 2026-12-01T09:00:00Z\n---\n\n# {heading}\n\n\
         {text} [#1].\n"
    )
}

/// The text of the exported file. A PDF is read back with the reader of the tools.
fn exported_text(path: &Path, format: ExportFormat) -> String {
    match format {
        ExportFormat::Docx => {
            let mut package = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
            let mut text = String::new();
            let mut document = package.by_name("word/document.xml").unwrap();
            document.read_to_string(&mut text).unwrap();
            text
        }
        ExportFormat::Pdf => {
            codemason_tools_extended::pdf_read::read_pdf(path, None, None, "text").unwrap()
        }
        ExportFormat::Html | ExportFormat::Bibtex | ExportFormat::Ris => {
            std::fs::read_to_string(path).unwrap()
        }
    }
}

/// The report that is asked for by its file is the one written, in every format,
/// with its own title and its own sources.
#[tokio::test]
async fn test_export_takes_a_report_by_its_file() {
    let item = Item::new();
    let row = |page: &str| COMPANION.replace("companion.example", page);
    item.write("CORPA-2026-12-01.md", &row("first.example"));
    let first = older("title: First title\n", "First title", "The first findings");
    item.write("RESEARCH-2026-12-01.md", &first);
    // The report that a tracker replaced on the same day: that day's companion is
    // the tracker's.
    let table = REPORT.split("## References Index").nth(1).unwrap();
    let table = table.replace("report.example", "kept.example");
    let kept = older("", "Kept heading", "The kept findings");
    let kept = format!("{kept}\n## References Index{table}");
    item.write("REPORT-2026-12-22.md", &kept);
    for (file, stem, text, title, page) in [
        (
            "RESEARCH-2026-12-01.md",
            "RESEARCH-2026-12-01",
            "The first findings",
            "First title",
            "https://first.example/a",
        ),
        (
            "REPORT-2026-12-22.md",
            "REPORT-2026-12-22",
            "The kept findings",
            "Kept heading",
            "https://kept.example/a",
        ),
        (
            "RESEARCH-2026-12-22.md",
            "RESEARCH-2026-12-22",
            "A report",
            "Tracker title",
            "https://report.example/a",
        ),
    ] {
        for format in ExportFormat::ALL {
            let which = ExportWhich::ReportFile(file.to_string());
            let path = item.export(format, which).await.expect(file);
            assert_eq!(name_of(&path), format!("{stem}.{}", format.extension()));
            let written = exported_text(&path, format);
            match format {
                ExportFormat::Pdf | ExportFormat::Docx | ExportFormat::Html => {
                    assert!(written.contains(text), "{file} {format}: {written}");
                    assert!(written.contains(title), "{file} {format}: {written}");
                }
                ExportFormat::Bibtex | ExportFormat::Ris => {
                    assert!(written.contains(page), "{file} {format}: {written}");
                    assert_eq!(written.matches("https://").count(), 1, "{written}");
                }
            }
        }
    }
    let kept = "---\nname: models\n---\n\n# Kept\n\nIt cites [#1].\n";
    item.write("REPORT-2026-12-22.md", kept);
    let which = ExportWhich::ReportFile("REPORT-2026-12-22.md".to_string());
    let error = item.export(ExportFormat::Bibtex, which).await.unwrap_err();
    let said = error.to_string();
    assert_eq!(
        said, "REPORT-2026-12-22.md has no list of sources to export",
        "not the sources of the tracker"
    );
}

/// Only a report in the item's own folder is exported by its file name.
#[tokio::test]
async fn test_export_by_file_stays_in_the_folder() {
    let item = Item::new();
    item.write("ASK.jsonl", "{}");
    item.write("DECK-2026-12-22.md", "# Deck");
    let beside = item.0.path().join("RESEARCH-2026-12-01.md");
    std::fs::write(&beside, REPORT).unwrap();
    std::fs::create_dir(item.dir().join("RESEARCH-2026-12-02.md")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&beside, item.dir().join("RESEARCH-2026-12-03.md")).unwrap();
    let absolute = beside.display().to_string();
    for file in [
        "../RESEARCH-2026-12-01.md",
        "./RESEARCH-2026-12-22.md",
        "RESEARCH-2026-12-01.md",
        "RESEARCH-2026-12-02.md",
        "RESEARCH-2026-12-03.md",
        "DECK-2026-12-22.md",
        "ASK.jsonl",
        absolute.as_str(),
        "",
    ] {
        let which = ExportWhich::ReportFile(file.to_string());
        let error = item.export(ExportFormat::Html, which).await.unwrap_err();
        assert!(error.to_string().contains("has no report"), "{error}");
    }
    assert!(!item.dir().join("export").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn test_export_refuses_a_newsletter_that_leads_out_of_the_folder() {
    let item = Item::new();
    let newsletter = item.finished("2026-12-22", &["One"]);
    let beside = item.0.path().join("private.md");
    std::fs::rename(&newsletter, &beside).unwrap();
    std::os::unix::fs::symlink(&beside, &newsletter).unwrap();
    for which in [newest(), named("2026-12-22")] {
        let error = item.export(ExportFormat::Html, which).await.unwrap_err();
        assert!(error.to_string().contains("newsletter"), "{error}");
    }
    assert!(!item.dir().join("export").exists());
}

#[test]
fn test_update_counts_are_read_from_the_frontmatter() {
    let item = Item::new();
    let counts = read_update_counts(&item.newsletter("2026-12-22", &["One", "Two"]));
    let wanted = UpdateCounts {
        added: 2,
        ..UpdateCounts::default()
    };
    assert_eq!(counts, Some(wanted));
    assert_eq!(wanted.news(), 2);
    let line = "1 added, 20 changed, 3 removed, 4 not confirmed";
    let read = |text: &str| read_update_counts(&item.write("UPDATE-2026-12-23.md", text));
    let counts = read(&format!("---\r\ncounts: {line}\r\n---\r\n")).unwrap();
    assert_eq!(counts.to_string(), line);
    assert_eq!((counts.news(), counts.unconfirmed), (24, 4));
    for bad in [
        String::new(),
        format!("counts: {line}\n"),
        format!("---\nedition: 2026-12-23\n---\n\ncounts: {line}\n"),
        "---\ncounts: many\n---\n".to_string(),
        "---\ncounts: 1 added, 2 changed\n---\n".to_string(),
        format!("---\ncounts: {line}, 5 more\n---\n"),
    ] {
        assert_eq!(read(&bad), None, "{bad}");
    }
    assert_eq!(read_update_counts(&item.dir().join("none.md")), None);
}

#[test]
fn test_export_update_flag_parses() {
    for (line, format, update) in [
        ("export models", ExportFormat::Pdf, false),
        ("export models --update", ExportFormat::Pdf, true),
        (
            "export --update models --format html",
            ExportFormat::Html,
            true,
        ),
    ] {
        let wanted = ResearchCliCommand::Export {
            name: "models".into(),
            format,
            update,
        };
        assert_eq!(ResearchCliCommand::parse(line), wanted, "{line}");
    }
    assert!(matches!(
        ResearchCliCommand::parse("export models --updates"),
        ResearchCliCommand::Invalid(m) if m.contains("--updates")
    ));
}
