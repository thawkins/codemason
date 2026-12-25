//! What the viewer's Comparison and Updates tabs read, and what a link in a
//! newsletter may open.

mod support;

use std::path::{Path, PathBuf};

use codemason_app_core::app::App;
use codemason_app_core::app::research_documents::{Answer, Edition, Found, ItemLink, Reading};
use codemason_app_core::app::research_documents::{Wanted, item_link};
use codemason_app_core::app::research_menu::ResearchKind;
use codemason_types::event::Event;

/// An App in a project of its own, with the folder of item `topic-a`.
fn project() -> (tempfile::TempDir, App, PathBuf) {
    let dir = crate::test_temp_dir().expect("temp dir");
    let item = dir.path().join("research/topic-a");
    std::fs::create_dir_all(&item).expect("item");
    let mut app = support::make_app();
    app.session.session_id = Some("s1".to_string());
    app.cwd_path = dir.path().to_path_buf();
    (dir, app, item)
}

fn edition(text: &str) -> Edition {
    text.parse().expect("an edition")
}

/// Write a finished edition whose newsletter says `text`.
fn write_edition(item: &Path, edition: &str, text: &str) {
    let news = format!("---\nedition: {edition}\n---\n\n{text}\n");
    std::fs::write(item.join(format!("UPDATE-{edition}.md")), news).expect("newsletter");
    std::fs::write(item.join(format!("SNAPSHOT-{edition}.json")), "{}").expect("snapshot");
}

/// A comparison of nothing, as a file holds it.
fn write_comparison(item: &Path, day: &str, topic: &str, version: u32) {
    let text = format!(
        r#"{{"version":{version},"topic":"{topic}","plan":{{"kind":"compare","ranked_by":"",
            "alternatives":[],"also_seen":[],"item_kind":"car","properties":[]}}}}"#
    );
    std::fs::write(item.join(format!("COMPARISON-{day}.json")), text).expect("comparison");
}

fn open(app: &mut App, wanted: Wanted) {
    let root = app.cwd_path.join("research");
    app.research_documents_open(root, "topic-a", wanted);
}

/// Wait until nothing is being read any more.
async fn settle(app: &mut App) {
    for _ in 0..1000 {
        if !app.research_documents.poll() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    panic!("the files were not read");
}

fn tracker() -> Wanted {
    Wanted {
        kind: ResearchKind::Track,
        ..Wanted::default()
    }
}

fn comparison() -> Wanted {
    Wanted {
        kind: ResearchKind::Compare,
        ..Wanted::default()
    }
}

#[tokio::test]
async fn test_the_newest_edition_opens_first() {
    let (_dir, mut app, item) = project();
    for day in ["2026-12-22", "2026-12-22-2", "2026-12-09"] {
        write_edition(&item, day, &format!("News of {day}"));
    }
    open(&mut app, tracker());
    assert_eq!(app.research_documents.editions, Reading::Waiting);
    settle(&mut app).await;
    let documents = &app.research_documents;
    let newest_first = ["2026-12-22-2", "2026-12-22", "2026-12-09"].map(edition);
    assert_eq!(documents.editions, Reading::Ready(newest_first.to_vec()));
    assert_eq!(documents.edition, Some(edition("2026-12-22-2")));
    let Reading::Ready(text) = &documents.newsletter else {
        panic!("{:?}", documents.newsletter);
    };
    assert_eq!(text.trim(), "News of 2026-12-22-2", "no frontmatter");
}

/// The edition that a card names is the open one, also when its snapshot is gone.
#[tokio::test]
async fn test_the_named_edition_opens() {
    let (_dir, mut app, item) = project();
    for day in ["2026-12-09", "2026-12-10", "2026-12-11"] {
        write_edition(&item, day, &format!("News of {day}"));
    }
    std::fs::remove_file(item.join("SNAPSHOT-2026-12-10.json")).expect("snapshot");
    let wanted = Wanted {
        edition: Some(edition("2026-12-10")),
        ..tracker()
    };
    open(&mut app, wanted);
    settle(&mut app).await;
    let documents = &app.research_documents;
    assert_eq!(documents.edition, Some(edition("2026-12-10")));
    assert!(matches!(&documents.newsletter, Reading::Ready(text) if text.contains("12-10")));
    let listed = ["2026-12-11", "2026-12-10", "2026-12-09"].map(edition);
    assert_eq!(documents.editions, Reading::Ready(listed.to_vec()));
}

/// After its first run a tracker has a snapshot and no newsletter.
#[tokio::test]
async fn test_a_first_run_has_no_edition() {
    let (_dir, mut app, item) = project();
    std::fs::write(item.join("SNAPSHOT-2026-12-09.json"), "{}").expect("snapshot");
    open(&mut app, tracker());
    settle(&mut app).await;
    let documents = &app.research_documents;
    assert_eq!(documents.editions, Reading::Ready(Vec::new()));
    assert_eq!(documents.edition, None);
    assert_eq!(documents.newsletter, Reading::NotAsked);
}

/// An answer counts only while its read is the one that is waited for.
#[tokio::test]
async fn test_a_late_answer_is_dropped() {
    let (_dir, mut app, item) = project();
    write_edition(&item, "2026-12-09", "News of the 9th");
    write_edition(&item, "2026-12-10", "News of the 10th");
    open(&mut app, tracker());
    settle(&mut app).await;
    let documents = &mut app.research_documents;
    documents.open_edition(edition("2026-12-09"));
    let late = documents.last_request();
    documents.open_edition(edition("2026-12-10"));
    let answer = |request| Answer {
        request,
        found: Found::Newsletter(Ok("Late news".to_string())),
    };
    assert!(!documents.accept(answer(late)), "another edition is open");
    assert_eq!(documents.newsletter, Reading::Waiting);
    settle(&mut app).await;
    let documents = &app.research_documents;
    assert!(matches!(&documents.newsletter, Reading::Ready(text) if text.contains("10th")));

    // The same item again, as another project's of the same name would be.
    let late = app.research_documents.last_request();
    open(&mut app, tracker());
    assert!(!app.research_documents.accept(answer(late)));
    assert!(!app.research_documents.accept(Answer {
        request: late,
        found: Found::Editions(Ok(vec![edition("2020-01-01")])),
    }));
    settle(&mut app).await;
    let first = Some(edition("2026-12-10"));
    assert_eq!(app.research_documents.edition, first);
}

/// A report of a day shows the comparison of that day, else the newest.
#[tokio::test]
async fn test_the_comparison_is_that_of_the_opened_day() {
    let (_dir, mut app, item) = project();
    open(&mut app, comparison());
    settle(&mut app).await;
    assert_eq!(app.research_documents.comparison, Reading::Ready(None));
    write_comparison(&item, "2026-12-09", "old", 1);
    write_comparison(&item, "2026-12-22", "new", 1);
    for (day, topic) in [
        (None, "new"),
        (Some("2026-12-09"), "old"),
        (Some("2026-12-15"), "new"),
    ] {
        let day = day.map(str::to_string);
        open(
            &mut app,
            Wanted {
                day,
                ..comparison()
            },
        );
        settle(&mut app).await;
        let Reading::Ready(Some(saved)) = &app.research_documents.comparison else {
            panic!("{:?}", app.research_documents.comparison);
        };
        assert_eq!(saved.comparison.topic, topic);
    }
}

#[tokio::test]
async fn test_an_unusable_file_says_why() {
    let (_dir, mut app, item) = project();
    for (version, text) in [(1, "{"), (99, "newer codemason")] {
        write_comparison(&item, "2026-12-22", "cars", version);
        if version == 1 {
            std::fs::write(item.join("COMPARISON-2026-12-22.json"), text).expect("file");
        }
        open(&mut app, comparison());
        settle(&mut app).await;
        let Reading::Failed(why) = &app.research_documents.comparison else {
            panic!("{:?}", app.research_documents.comparison);
        };
        assert!(why.contains("COMPARISON-2026-12-22.json"), "{why}");
        assert!(version == 1 || why.contains(text), "{why}");
    }
    let wanted = Wanted {
        edition: Some(edition("2026-12-09")),
        report: true,
        ..tracker()
    };
    open(&mut app, wanted);
    settle(&mut app).await;
    let documents = &app.research_documents;
    let why = "UPDATE-2026-12-09.md cannot be read";
    assert!(matches!(&documents.newsletter, Reading::Failed(e) if e.starts_with(why)));
    let why = "this item has no report".to_string();
    assert_eq!(documents.report, Reading::Failed(why));
}

/// The report is read beside a newsletter, for the Report tab.
#[tokio::test]
async fn test_the_report_is_read_when_another_file_is_open() {
    let (_dir, mut app, item) = project();
    let path = item.join("RESEARCH-2026-12-22.md");
    std::fs::write(&path, "---\nname: topic-a\n---\n\n# All items\n").expect("report");
    open(&mut app, tracker());
    settle(&mut app).await;
    assert_eq!(app.research_documents.report, Reading::NotAsked);
    let report = true;
    open(
        &mut app,
        Wanted {
            report,
            ..tracker()
        },
    );
    settle(&mut app).await;
    let Reading::Ready(report) = &app.research_documents.report else {
        panic!("{:?}", app.research_documents.report);
    };
    assert_eq!(
        (&report.path, report.markdown.trim()),
        (&path, "# All items")
    );
}

/// A document is page and model text: its links lead to the web or to a report of
/// the same item, and nowhere else.
#[test]
fn test_a_link_stays_in_the_folder_of_the_item() {
    let (dir, _app, item) = project();
    let write = |path: PathBuf| std::fs::write(path, "# R").expect("file");
    write(item.join("RESEARCH-2026-12-09.md"));
    write(item.join("REPORT-2026-12-09.md"));
    write(item.join("ASK.jsonl"));
    write(dir.path().join("research/RESEARCH-2026-12-09.md"));
    write(dir.path().join("RESEARCH-2026-12-01.md"));
    std::fs::create_dir_all(item.join("RESEARCH-2026-12-02.md")).expect("folder");
    for file in ["RESEARCH-2026-12-09.md", "REPORT-2026-12-09.md"] {
        assert_eq!(item_link(&item, file), ItemLink::Report(item.join(file)));
    }
    for url in [
        "https://a.example/x",
        "http://a.example",
        "HTTPS://a.example",
    ] {
        assert_eq!(item_link(&item, url), ItemLink::Web(url.to_string()));
    }
    let outside = dir.path().join("RESEARCH-2026-12-01.md");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, item.join("RESEARCH-2026-12-03.md")).expect("link");
    let absolute = outside.display().to_string();
    for target in [
        "../RESEARCH-2026-12-09.md",
        "../../RESEARCH-2026-12-01.md",
        "./RESEARCH-2026-12-09.md",
        "sub/RESEARCH-2026-12-09.md",
        "..\\RESEARCH-2026-12-09.md",
        "RESEARCH-2026-12-08.md",
        "RESEARCH-2026-12-02.md",
        "RESEARCH-2026-12-03.md",
        "RESEARCH-2026-12-09.md#top",
        "ASK.jsonl",
        absolute.as_str(),
        "file:///etc/passwd",
        "javascript:alert(1)",
        "mailto:a@b.example",
        "//a.example/x",
        "",
    ] {
        assert_eq!(item_link(&item, target), ItemLink::Nowhere, "{target}");
    }
}

/// The transcript names what could not be opened. Only a deck is called a deck.
#[tokio::test]
async fn test_a_file_that_cannot_be_opened_is_named_for_what_it_is() {
    for (file, word) in [
        ("UPDATE-2026-12-22.md", "newsletter"),
        ("RESEARCH-2026-12-22.md", "report"),
        ("REPORT-2026-12-22.md", "report"),
        ("CHANGES-2026-12-22.md", "list of changes"),
        ("DECK-2026-12-22.md", "deck"),
    ] {
        let (_dir, mut app, item) = project();
        let mut bus = app.event_bus.subscribe();
        app.research_open_deck_from_menu("topic-a", &item.join(file));
        let wait = std::time::Duration::from_secs(20);
        let text = tokio::time::timeout(wait, async {
            loop {
                if let Event::ReportBlock { text, .. } = bus.recv().await.expect("an event") {
                    break text;
                }
            }
        });
        let text = text.await.expect("it is reported");
        assert!(
            text.contains(&format!("failed to read the {word} ")),
            "{text}"
        );
        assert_eq!(text.contains("the deck"), word == "deck", "{text}");
    }
}

/// The open edition is exported, not the newest.
#[tokio::test]
async fn test_the_open_edition_is_exported() {
    let (_dir, mut app, item) = project();
    let report = "---\nname: topic-a\ntitle: A\ntopic: A\nstatus: completed\ntype: track\n\
                  created: 2026-12-01T09:00:00Z\nmodified: 2026-12-01T09:00:00Z\n---\n\n# A\n";
    std::fs::write(item.join("RESEARCH-2026-12-01.md"), report).expect("report");
    write_edition(&item, "2026-12-09", "Old news");
    write_edition(&item, "2026-12-22", "New news");
    let mut bus = app.event_bus.subscribe();
    let format = codemason_app_core::app::research_menu::ExportFormat::Html;
    app.research_export_edition_from_menu("topic-a", edition("2026-12-09"), format);
    let wait = std::time::Duration::from_secs(20);
    let text = tokio::time::timeout(wait, async {
        loop {
            if let Event::ReportBlock { text, .. } = bus.recv().await.expect("an event") {
                break text;
            }
        }
    });
    let text = text.await.expect("it is reported");
    let html = std::fs::read_to_string(item.join("export/UPDATE-2026-12-09.html"));
    assert!(html.expect(&text).contains("Old news"));
    assert!(!item.join("export/UPDATE-2026-12-22.html").exists());
}

/// The transcript's next block.
async fn next_block(bus: &mut tokio::sync::broadcast::Receiver<Event>) -> String {
    let wait = std::time::Duration::from_secs(20);
    let text = tokio::time::timeout(wait, async {
        loop {
            if let Event::ReportBlock { text, .. } = bus.recv().await.expect("an event") {
                break text;
            }
        }
    });
    text.await.expect("it is reported")
}

/// A newsletter or a comparison that is a link out of the item's folder is not read.
#[cfg(unix)]
#[tokio::test]
async fn test_a_file_that_leads_out_of_the_folder_is_not_read() {
    let (dir, mut app, item) = project();
    let link = |outside: &str, file: &str| {
        let outside = dir.path().join(outside);
        std::os::unix::fs::symlink(outside, item.join(file)).expect("link");
    };
    std::fs::write(dir.path().join("private.md"), "Private text").expect("a private file");
    link("private.md", "UPDATE-2026-12-22.md");
    std::fs::write(item.join("SNAPSHOT-2026-12-22.json"), "{}").expect("snapshot");
    write_comparison(dir.path(), "2026-12-01", "private", 1);
    link("COMPARISON-2026-12-01.json", "COMPARISON-2026-12-22.json");
    let why = "not a file of the item's folder";
    open(&mut app, tracker());
    settle(&mut app).await;
    let newsletter = &app.research_documents.newsletter;
    assert!(
        matches!(newsletter, Reading::Failed(e) if e.contains(why)),
        "{newsletter:?}"
    );
    open(&mut app, comparison());
    settle(&mut app).await;
    let read = &app.research_documents.comparison;
    assert!(
        matches!(read, Reading::Failed(e) if e.contains(why) && e.contains("COMPARISON-2026-12-22")),
        "{read:?}"
    );

    // A card and a link open their file by its path.
    link("private.md", "RESEARCH-2026-12-03.md");
    for file in ["UPDATE-2026-12-22.md", "RESEARCH-2026-12-03.md"] {
        let mut bus = app.event_bus.subscribe();
        app.research_open_deck_from_menu("topic-a", &item.join(file));
        let text = next_block(&mut bus).await;
        assert!(text.contains(why) && !text.contains("Private"), "{text}");
    }
}

/// Nothing is said to be read for ever: not for a name that no item can have.
#[tokio::test]
async fn test_a_name_that_no_item_can_have_fails() {
    let (_dir, mut app, _item) = project();
    let root = app.cwd_path.join("research");
    let news = Wanted {
        edition: Some(edition("2026-12-22")),
        report: true,
        ..tracker()
    };
    app.research_documents_open(root.clone(), "../topic-a", news);
    let documents = &app.research_documents;
    assert!(!documents.is_waiting());
    assert!(matches!(&documents.editions, Reading::Failed(why) if !why.is_empty()));
    assert!(matches!(documents.newsletter, Reading::Failed(_)));
    assert!(matches!(documents.report, Reading::Failed(_)));
    assert_eq!(documents.comparison, Reading::NotAsked);
    app.research_documents_open(root, "../topic-a", comparison());
    let documents = &app.research_documents;
    assert!(matches!(documents.comparison, Reading::Failed(_)));
    assert_eq!(documents.editions, Reading::NotAsked);
}

/// Nor for a read that stops short.
#[tokio::test]
async fn test_a_read_that_panics_fails() {
    let (_dir, mut app, _item) = project();
    let documents = &mut app.research_documents;
    documents.read_newsletter(|| panic!("a bug in the reader"));
    settle(&mut app).await;
    let read = &app.research_documents.newsletter;
    assert!(
        matches!(read, Reading::Failed(why) if !why.is_empty()),
        "{read:?}"
    );
}

/// The report that is open is exported, not the newest.
#[tokio::test]
async fn test_the_open_report_is_exported() {
    let (_dir, mut app, item) = project();
    let format = codemason_app_core::app::research_menu::ExportFormat::Html;
    for (day, text) in [("2026-12-01", "Old text"), ("2026-12-22", "New text")] {
        let report = format!(
            "---\nname: topic-a\ntitle: A\ntopic: A\nstatus: complete\ntype: track\n\
             created: {day}T09:00:00Z\nmodified: {day}T09:00:00Z\n---\n\n# A\n\n{text}\n"
        );
        std::fs::write(item.join(format!("RESEARCH-{day}.md")), report).expect("report");
    }
    for (file, stem, text) in [
        ("RESEARCH-2026-12-01.md", "RESEARCH-2026-12-01", "Old text"),
        // Any other file of the item stands for its newest report.
        ("DECK-2026-12-01.md", "RESEARCH-2026-12-22", "New text"),
    ] {
        let mut bus = app.event_bus.subscribe();
        app.research_export_report_from_menu("topic-a", &item.join(file), format);
        let said = next_block(&mut bus).await;
        let html = std::fs::read_to_string(item.join(format!("export/{stem}.html")));
        assert!(html.expect(&said).contains(text), "{said}");
    }
}

/// An item is what its newest report says, else what its files are, else what the
/// opened file is.
#[test]
fn test_the_type_is_that_of_the_item() {
    use codemason_app_core::app::research_documents::item_kind;
    let report = |kind: &str| {
        format!(
            "---\nname: topic-a\ntitle: A\ntopic: A\nstatus: complete\n{kind}\
             created: 2026-12-01T09:00:00Z\nmodified: 2026-12-01T09:00:00Z\n---\n\n# A\n"
        )
    };
    let (plain, track, compare) = (
        report(""),
        report("type: track\n"),
        report("type: compare\n"),
    );
    let newest = "RESEARCH-2026-12-22.md";
    let news = "UPDATE-2026-12-22.md";
    let first = "REPORT-2026-12-01.md";
    let snapshot = ("SNAPSHOT-2026-12-22.json", "{}");
    let grid = ("COMPARISON-2026-12-22.json", "{}");
    let cases: [(&[(&str, &str)], &str, ResearchKind); 11] = [
        (
            &[(newest, &track), (first, &plain)],
            first,
            ResearchKind::Track,
        ),
        (
            &[(newest, &compare), (first, &plain)],
            first,
            ResearchKind::Compare,
        ),
        (&[(newest, &plain)], newest, ResearchKind::Report),
        // Left by a tracker that was killed before it wrote its report.
        (
            &[(newest, &plain), (news, ""), snapshot],
            newest,
            ResearchKind::Report,
        ),
        (&[(newest, &plain), (news, "")], news, ResearchKind::Track),
        (&[(newest, "broken"), snapshot], newest, ResearchKind::Track),
        (&[(first, &plain), snapshot], first, ResearchKind::Track),
        (&[(first, &plain), grid], first, ResearchKind::Compare),
        (&[(first, &track)], first, ResearchKind::Track),
        (
            &[(first, &plain), ("SNAPSHOT-notes.json", "")],
            first,
            ResearchKind::Report,
        ),
        (
            &[(newest, &track), ("DECK-2026-12-22.md", "")],
            "DECK-2026-12-22.md",
            ResearchKind::Track,
        ),
    ];
    for (files, opened, kind) in cases {
        let (_dir, _app, item) = project();
        for (file, text) in files {
            std::fs::write(item.join(file), text).expect("file");
        }
        assert_eq!(item_kind(&item, &item.join(opened)), kind, "{files:?}");
    }
}
