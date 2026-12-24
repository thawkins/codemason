//! Tests for the Research menu's List backend: the rows
//! [`research_index`](codemason_app_core::app::research_menu::research_index)
//! reads for the dialog, and the App scan that reads them off the UI thread
//! (`App::open_research_list` and `App::poll_research_list`).
//!
//! The items are written into a scratch tree under `target/temp`, never the
//! repository, so each test owns everything it asserts on.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::App;
use codemason_app_core::app::research_menu::{
    ResearchKind, ResearchRow, ResearchSort, STATUS_RUNNING, STATUS_UNREADABLE, research_index,
    search_and_sort, with_live_runs,
};

/// A scratch project directory holding the research items a test writes,
/// removed on drop.
struct Scratch {
    /// The project directory, whose `research/` root the tests fill.
    root: std::path::PathBuf,
}

impl Scratch {
    /// An empty project directory.
    ///
    /// # Arguments
    ///
    /// * `name` - a unique suffix, so two tests never share a directory.
    fn new(name: &str) -> Self {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/temp")
            .join(format!("research-index-{name}-{}", std::process::id()));
        // A leftover from an interrupted run would otherwise leak into it.
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("research")).expect("research root");
        Self { root }
    }

    /// The project's `research/` root.
    fn research(&self) -> std::path::PathBuf {
        self.root.join("research")
    }

    /// Write `research/<name>/<file>` holding an item's report frontmatter.
    ///
    /// # Arguments
    ///
    /// * `name` - the item's name (its directory name).
    /// * `file` - the report file name, dated or the legacy undated one.
    /// * `title` - the item's title.
    /// * `status` - the `status:` frontmatter value.
    /// * `modified` - the `modified:` frontmatter instant, which orders the
    ///   list.
    fn item(&self, name: &str, file: &str, title: &str, status: &str, modified: &str) -> &Self {
        let dir = self.research().join(name);
        std::fs::create_dir_all(&dir).expect("research item dir");
        std::fs::write(
            dir.join(file),
            format!(
                "---\nname: {name}\ntitle: {title}\ntopic: {title}\nstatus: {status}\n\
                 created: 2025-01-01T00:00:00Z\nmodified: {modified}\n---\n\n\
                 # {title}\n\n## Executive Summary\n\nA fixture report.\n"
            ),
        )
        .expect("report file");
        self
    }

    /// Create an empty directory under the research root, as a folder that is
    /// not an item (`_templates`, or an item whose report was never written).
    ///
    /// # Arguments
    ///
    /// * `name` - the directory name.
    fn dir(&self, name: &str) -> &Self {
        std::fs::create_dir_all(self.research().join(name)).expect("research dir");
        self
    }

    /// The rows the dialog shows for this project.
    fn rows(&self) -> Vec<ResearchRow> {
        research_index(&self.research())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn test_research_index_lists_items_newest_first() {
    let scratch = Scratch::new("order");
    scratch
        .item(
            "older-run",
            "RESEARCH-2025-01-05.md",
            "Older run",
            "complete",
            "2025-01-05T09:00:00Z",
        )
        .item(
            "newer-run",
            "RESEARCH-2025-02-14.md",
            "Newer run",
            "in-progress",
            "2025-02-14T09:00:00Z",
        );
    let rows = scratch.rows();
    let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(
        names,
        ["newer-run", "older-run"],
        "the newest item is first, as /research list sorts"
    );
    assert_eq!(rows[0].title, "Newer run");
    assert_eq!(rows[0].status, "in-progress");
    assert_eq!(rows[0].topic, "Newer run");
    assert_eq!(
        rows[0].updated(),
        "2025-02-14",
        "the Updated column is the day it was last written"
    );
}

/// R-32/R-34: archived items are listed with their status (the dialog hides
/// them behind its chip), a folder with no report is listed as unreadable
/// rather than hidden, and `_templates` is still not an item. (Before R-32
/// archived items and report-less folders were skipped; the plan changed that
/// rule, so this test replaced the one pinning it.)
#[test]
fn test_research_index_lists_archived_and_unreadable_items_and_skips_folders() {
    let scratch = Scratch::new("skips");
    scratch
        .item(
            "kept",
            "RESEARCH-2025-02-14.md",
            "Kept",
            "complete",
            "2025-02-14T09:00:00Z",
        )
        .item(
            "archived-run",
            "RESEARCH-2025-02-13.md",
            "Archived run",
            "archived",
            "2025-02-13T09:00:00Z",
        )
        .dir("no-report-yet")
        .dir("_templates");
    let rows = scratch.rows();
    let named: Vec<(&str, &str)> = rows
        .iter()
        .map(|row| (row.name.as_str(), row.status.as_str()))
        .collect();
    assert_eq!(
        named,
        [
            ("kept", "complete"),
            ("archived-run", "archived"),
            ("no-report-yet", STATUS_UNREADABLE),
        ],
    );
}

/// R-34: a run going now is merged in: its listed item reads `running`, and a
/// run with no report yet gets a row of its own, first.
#[test]
fn test_research_index_merges_live_runs() {
    let scratch = Scratch::new("live");
    scratch.item(
        "kept",
        "RESEARCH-2025-02-14.md",
        "Kept",
        "complete",
        "2025-02-14T09:00:00Z",
    );
    let rows = with_live_runs(
        &scratch.rows(),
        [
            ("kept", "kept topic", ResearchKind::Report),
            ("fresh", "a new topic", ResearchKind::Track),
        ],
    );
    let named: Vec<(&str, &str, &str)> = rows
        .iter()
        .map(|row| (row.name.as_str(), row.title.as_str(), row.status.as_str()))
        .collect();
    assert_eq!(
        named,
        [
            ("fresh", "a new topic", STATUS_RUNNING),
            ("kept", "Kept", STATUS_RUNNING),
        ]
    );
}

#[test]
fn test_research_index_reads_the_legacy_undated_report() {
    let scratch = Scratch::new("legacy");
    scratch.item(
        "old-style",
        "RESEARCH.md",
        "Old style",
        "complete",
        "2025-01-01T00:00:00Z",
    );
    let rows = scratch.rows();
    assert_eq!(rows.len(), 1, "an undated RESEARCH.md is still an item");
    assert_eq!(rows[0].title, "Old style");
}

#[test]
fn test_research_index_of_a_project_with_no_research_root_is_empty() {
    let scratch = Scratch::new("empty");
    std::fs::remove_dir_all(scratch.research()).expect("remove research root");
    assert!(
        scratch.rows().is_empty(),
        "a project that never ran research lists nothing rather than failing"
    );
}

/// Wait for the scan [`App::open_research_list`] spawned to land and be applied
/// by [`App::poll_research_list`], which the window's housekeeping pass runs.
///
/// A scan that lands for another project is replaced rather than applied, so
/// the wait is for rows, not for the first pass that had something to take.
async fn settle(app: &mut App) {
    for _ in 0..600 {
        app.poll_research_list();
        if app.research_list_rows().is_some() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    panic!("the research list scan did not land within 3s");
}

/// The rows a settled scan left, which every caller of [`settle`] reads.
fn rows_of(app: &App) -> &[ResearchRow] {
    app.research_list_rows()
        .expect("the applied scan sets the rows")
}

#[tokio::test]
async fn test_research_list_rows_reads_the_focused_sessions_research_root() {
    let scratch = Scratch::new("app");
    scratch.item(
        "from-session",
        "RESEARCH-2025-02-14.md",
        "From the session",
        "complete",
        "2025-02-14T09:00:00Z",
    );
    let mut app: App = support::make_app();
    app.cwd_path = scratch.root.clone();
    // The scan is not waited for: opening the dialog must not open every report
    // on the thread that draws the window, so a fresh open has no rows yet.
    app.open_research_list();
    assert!(
        app.research_list_rows().is_none(),
        "the dialog has nothing to draw until the scan lands"
    );
    settle(&mut app).await;
    let rows = rows_of(&app);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name, "from-session");
    assert_eq!(rows[0].title, "From the session");
}

#[tokio::test]
async fn test_research_list_scan_of_another_project_is_not_shown() {
    let first = Scratch::new("first");
    first.item(
        "from-first",
        "RESEARCH-2025-02-14.md",
        "From the first project",
        "complete",
        "2025-02-14T09:00:00Z",
    );
    let second = Scratch::new("second");
    second.item(
        "from-second",
        "RESEARCH-2025-02-14.md",
        "From the second project",
        "complete",
        "2025-02-15T09:00:00Z",
    );
    let mut app: App = support::make_app();
    app.cwd_path = first.root.clone();
    app.open_research_list();
    // The reader moves to another session while the scan is still running, so
    // what it read is not the list in front of them: the pass re-reads this
    // project rather than showing the other one's items.
    app.cwd_path = second.root.clone();
    settle(&mut app).await;
    let rows = rows_of(&app);
    let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(
        names,
        ["from-second"],
        "the rows are the project in front of the reader, not the one scanned"
    );
}

/// R-29: the List reads only a report's frontmatter, so a body it never needs
/// (here, bytes that are not text) neither costs a read nor hides the item.
#[test]
fn test_research_index_reads_only_the_frontmatter() {
    let scratch = Scratch::new("frontmatter-only");
    let dir = scratch.research().join("binary-body");
    std::fs::create_dir_all(&dir).expect("research item dir");
    let mut report = b"---\nname: binary-body\ntitle: Binary body\ntopic: Binary body\n\
        status: complete\ncreated: 2025-01-01T00:00:00Z\nmodified: 2025-01-02T00:00:00Z\n---\n\n"
        .to_vec();
    report.extend(std::iter::repeat_n(0xFF_u8, 256 * 1024));
    std::fs::write(dir.join("RESEARCH-2025-01-02.md"), report).expect("report file");

    let rows = scratch.rows();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].title, "Binary body");
}

/// R-29 review: a report whose frontmatter follows blank lines, or opens with
/// an indented fence, is still listed, as `split_frontmatter` accepts it.
#[test]
fn test_research_index_accepts_leading_blank_lines() {
    let scratch = Scratch::new("leading-blank");
    let dir = scratch.research().join("leading-blank");
    std::fs::create_dir_all(&dir).expect("research item dir");
    std::fs::write(
        dir.join("RESEARCH-2025-01-02.md"),
        "\n\n  ---\nname: leading-blank\ntitle: Leading blank\ntopic: Leading blank\n\
         status: complete\ncreated: 2025-01-01T00:00:00Z\nmodified: 2025-01-02T00:00:00Z\n\
         ---\n\n# Leading blank\n",
    )
    .expect("report file");
    let rows = scratch.rows();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].title, "Leading blank");
}

/// Items of the same time are listed by name, not in the order of the disk.
#[test]
fn test_research_index_lists_items_of_the_same_time_by_name() {
    let scratch = Scratch::new("same-time");
    let names: Vec<String> = ('a'..='p').map(|letter| format!("item-{letter}")).collect();
    for name in names.iter().rev() {
        let modified = "2025-02-14T09:00:00Z";
        scratch.item(name, "RESEARCH-2025-02-14.md", name, "complete", modified);
    }
    let mut rows = scratch.rows();
    let listed: Vec<String> = rows.iter().map(|row| row.name.clone()).collect();
    assert_eq!(listed, names);
    search_and_sort(&mut rows, "", ResearchSort::Updated, false);
    let sorted: Vec<String> = rows.into_iter().map(|row| row.name).collect();
    assert_eq!(sorted, names);
}

/// R-35: the search keeps rows matching name, title, topic or status, ignoring
/// case, and each column sorts both ways.
#[test]
fn test_research_index_search_and_sort() {
    let scratch = Scratch::new("search-sort");
    scratch
        .item(
            "beta",
            "RESEARCH-2025-02-14.md",
            "Async Runtimes",
            "complete",
            "2025-02-14T09:00:00Z",
        )
        .item(
            "alpha",
            "RESEARCH-2025-02-13.md",
            "Zig build system",
            "draft",
            "2025-02-13T09:00:00Z",
        );
    let names =
        |rows: &[ResearchRow]| -> Vec<String> { rows.iter().map(|row| row.name.clone()).collect() };
    let mut rows = scratch.rows();
    search_and_sort(&mut rows, "ASYNC", ResearchSort::Updated, false);
    assert_eq!(names(&rows), ["beta"], "the title matches, ignoring case");
    let mut rows = scratch.rows();
    search_and_sort(&mut rows, "draft", ResearchSort::Updated, false);
    assert_eq!(names(&rows), ["alpha"], "the status matches");
    let mut rows = scratch.rows();
    search_and_sort(&mut rows, "", ResearchSort::Name, true);
    assert_eq!(names(&rows), ["alpha", "beta"]);
    search_and_sort(&mut rows, " ", ResearchSort::Name, false);
    assert_eq!(names(&rows), ["beta", "alpha"]);
    search_and_sort(&mut rows, "", ResearchSort::Updated, true);
    assert_eq!(names(&rows), ["alpha", "beta"], "oldest first");
}

/// PR #242 review: the List merges only the live runs started in its own
/// project; a run in another project's session is left out, even when it
/// shares a name with one of this project's items.
#[test]
fn test_research_runs_in_project_leaves_out_another_projects_runs() {
    use codemason_app_core::research_progress::ResearchProgress;
    let here = Scratch::new("runs-here");
    let there = Scratch::new("runs-there");
    let mut app: App = support::make_app();
    app.cwd_path = there.root.clone();
    app.begin_research_progress(ResearchProgress::new("shared", "elsewhere"));
    app.cwd_path = here.root.clone();
    app.begin_research_progress(ResearchProgress::new("local", "here"));
    let names: Vec<&str> = app
        .research_runs_in_project()
        .map(|run| run.name.as_str())
        .collect();
    assert_eq!(names, ["local"]);
}

/// PR #242 review: a run that finishes while the List is open is read again
/// from disk, so its row shows the status it wrote instead of vanishing.
#[tokio::test]
async fn test_research_list_reads_again_when_a_run_finishes() {
    use codemason_app_core::research_progress::ResearchProgress;
    let scratch = Scratch::new("rescan");
    let mut app: App = support::make_app();
    app.cwd_path = scratch.root.clone();
    app.open_research_list();
    settle(&mut app).await;
    assert_eq!(rows_of(&app).len(), 0, "the project starts with no items");
    app.begin_research_progress(ResearchProgress::new("fresh", "a topic"));
    app.rescan_research_list_after_runs();
    // The run writes its report and finishes.
    scratch.item(
        "fresh",
        "RESEARCH-2025-03-01.md",
        "Fresh",
        "complete",
        "2025-03-01T09:00:00Z",
    );
    if let Some(run) = app.research_progress.last_mut() {
        run.done = true;
    }
    app.rescan_research_list_after_runs();
    assert!(
        app.research_list_rows().is_some(),
        "the rows on screen stay while the new scan runs"
    );
    for _ in 0..600 {
        app.poll_research_list();
        if rows_of(&app).iter().any(|row| row.name == "fresh") {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    panic!("the finished run's item was not read within 3s");
}

/// Write `file` of item `name` with `lines` more in its frontmatter.
fn typed(scratch: &Scratch, name: &str, lines: &str) {
    let dir = scratch.research().join(name);
    std::fs::create_dir_all(&dir).expect("item dir");
    let report = format!(
        "---\nname: {name}\ntitle: {name}\ntopic: a topic\nstatus: complete\n{lines}\
         created: 2026-12-01T09:00:00Z\nmodified: 2026-12-01T09:00:00Z\n---\n\n# {name}\n"
    );
    std::fs::write(dir.join("RESEARCH-2026-12-01.md"), report).expect("report");
}

/// The type of each row, by name.
fn kinds(rows: &[ResearchRow]) -> std::collections::BTreeMap<&str, ResearchKind> {
    rows.iter()
        .map(|row| (row.name.as_str(), row.kind))
        .collect()
}

/// The type is the one that the viewer finds: the newest report says it, and the
/// item's files do when no report can be read.
#[test]
fn test_row_type_from_frontmatter() {
    let scratch = Scratch::new("types");
    typed(&scratch, "a-report", "type: report\n");
    typed(&scratch, "a-comparison", "type: compare\n");
    typed(&scratch, "a-tracker", "type: track\n");
    for (name, file) in [
        ("broken-tracker", "SNAPSHOT-2026-12-01.json"),
        ("broken-comparison", "COMPARISON-2026-12-01.json"),
        ("only-a-deck", "DECK-2026-12-01.md"),
    ] {
        scratch.dir(name);
        std::fs::write(scratch.research().join(name).join(file), "{}").expect("file");
    }
    let rows = scratch.rows();
    let expected = [
        ("a-comparison", ResearchKind::Compare),
        ("a-report", ResearchKind::Report),
        ("a-tracker", ResearchKind::Track),
        ("broken-comparison", ResearchKind::Compare),
        ("broken-tracker", ResearchKind::Track),
        ("only-a-deck", ResearchKind::Report),
    ];
    assert_eq!(kinds(&rows), expected.into());
}

#[test]
fn test_old_items_are_reports_even_competitive_ones() {
    let scratch = Scratch::new("old-types");
    typed(&scratch, "plain", "");
    let line = "invocation: \"/research create rivals three rivals --mode competitive\"\n";
    typed(&scratch, "rivals", line);
    let rows = scratch.rows();
    let expected = [
        ("plain", ResearchKind::Report),
        ("rivals", ResearchKind::Report),
    ];
    assert_eq!(kinds(&rows), expected.into());
}

/// The counts are those of the newest finished edition. What is not known is left
/// out and never shown as zero.
#[test]
fn test_tracker_row_shows_last_counts() {
    let scratch = Scratch::new("counts");
    let edition = |name: &str, edition: &str, counts: &str, finished: bool| {
        let dir = scratch.research().join(name);
        let news = format!("---\nedition: {edition}\n{counts}\n---\n\n# News\n");
        std::fs::write(dir.join(format!("UPDATE-{edition}.md")), news).expect("newsletter");
        if finished {
            std::fs::write(dir.join(format!("SNAPSHOT-{edition}.json")), "{}").expect("snapshot");
        }
    };
    let of = |added: usize, changed: usize, removed: usize, unconfirmed: usize| {
        format!(
            "counts: {added} added, {changed} changed, {removed} removed, \
             {unconfirmed} not confirmed"
        )
    };
    for name in ["first-run", "full", "quiet", "some", "unreadable", "news"] {
        typed(&scratch, name, "type: track\n");
    }
    edition("full", "2026-12-08-9", &of(9, 9, 9, 9), true);
    edition("full", "2026-12-08-10", &of(4, 2, 1, 3), true);
    // Left by a run that was killed before it finished the edition.
    edition("full", "2026-12-09", &of(7, 7, 7, 7), false);
    edition("quiet", "2026-12-08", &of(0, 0, 0, 5), true);
    edition("some", "2026-12-08", &of(3, 0, 0, 0), true);
    edition("unreadable", "2026-12-08", "counts: **many** added", true);
    edition("news", "2026-12-08", "previous: 2026-12-01", true);
    typed(&scratch, "a-report", "");
    edition("a-report", "2026-12-08", &of(4, 2, 1, 3), true);

    let rows = scratch.rows();
    let counts: std::collections::BTreeMap<&str, Option<&str>> = rows
        .iter()
        .map(|row| (row.name.as_str(), row.counts.as_deref()))
        .collect();
    let expected = [
        ("a-report", None),
        ("first-run", None),
        ("full", Some("+4, 2 changed, -1")),
        ("news", None),
        ("quiet", Some("No changes")),
        ("some", Some("+3")),
        ("unreadable", None),
    ];
    assert_eq!(counts, expected.into());
}

/// A title and a topic are text from a file: one line without anything hidden, and
/// Markdown in it stays as it is.
#[test]
fn test_a_title_from_a_file_is_one_plain_line() {
    let scratch = Scratch::new("plain-title");
    let title = "**Bold** [a](http://x.example) \u{202e}evil\u{200b} \u{1b}[31mred";
    let long = "word ".repeat(4000);
    scratch.item(
        "hidden-marks",
        "RESEARCH-2026-12-01.md",
        title,
        "complete",
        "2026-12-01T09:00:00Z",
    );
    scratch.item(
        "long-title",
        "RESEARCH-2026-12-01.md",
        &long,
        "complete",
        "2026-12-01T08:00:00Z",
    );
    let rows = scratch.rows();
    assert_eq!(rows[0].title, "**Bold** [a](http://x.example) evil red");
    assert_eq!(rows[0].topic, rows[0].title);
    assert!(rows[1].title.starts_with("word word"));
    assert!(rows[1].title.chars().count() <= 1000);
}

/// Types sort by their names, newest first within one. A run that has written
/// nothing yet has the type it was started with, and one that turns a report into
/// a tracker leaves it a report until its newsletter is there.
#[test]
fn test_rows_sort_by_type_and_a_run_brings_its_own() {
    let scratch = Scratch::new("sort-type");
    typed(&scratch, "z-comparison", "type: compare\n");
    typed(&scratch, "a-report", "");
    let mut rows = with_live_runs(
        &scratch.rows(),
        [
            ("a-report", "a topic", ResearchKind::Track),
            ("m-new", "a topic", ResearchKind::Track),
        ],
    );
    assert_eq!(kinds(&rows)["a-report"], ResearchKind::Report);
    assert_eq!(kinds(&rows)["m-new"], ResearchKind::Track);
    let names =
        |rows: &[ResearchRow]| -> Vec<String> { rows.iter().map(|row| row.name.clone()).collect() };
    search_and_sort(&mut rows, "", ResearchSort::Type, true);
    assert_eq!(names(&rows), ["z-comparison", "a-report", "m-new"]);
    search_and_sort(&mut rows, "", ResearchSort::Type, false);
    assert_eq!(names(&rows), ["m-new", "a-report", "z-comparison"]);
}

/// The title and topic of a run without an item are the user's own words, and are
/// shown as one plain line like those of an item.
#[test]
fn test_a_run_without_an_item_has_a_plain_title() {
    let topic = "first\nsecond \u{202e}evil";
    let rows = with_live_runs(&[], [("fresh", topic, ResearchKind::Report)]);
    assert_eq!(rows[0].title, "first second evil");
    assert_eq!(rows[0].topic, "first second evil");
}

/// A scheduled update has no card, but holds its item: the List knows it, and
/// reads the items again when it is done.
#[tokio::test]
async fn test_the_list_knows_the_items_that_a_scheduled_update_holds() {
    use codemason_research::run_claim::ItemRunClaim;
    let scratch = Scratch::new("claimed");
    let other = Scratch::new("claimed-elsewhere");
    typed(&scratch, "held", "");
    let mut app: App = support::make_app();
    app.cwd_path = scratch.root.clone();
    app.open_research_list();
    settle(&mut app).await;
    let held = ItemRunClaim::try_claim(&scratch.research(), "held").expect("claim");
    let _elsewhere = ItemRunClaim::try_claim(&other.research(), "elsewhere").expect("claim");
    app.rescan_research_list_after_runs();
    assert_eq!(app.research_claimed(), ["held"]);
    assert!(app.has_pending_work(), "the window wakes for its end");

    typed(&scratch, "held", "type: track\n");
    drop(held);
    app.rescan_research_list_after_runs();
    assert_eq!(app.research_claimed(), Vec::<String>::new());
    for _ in 0..600 {
        app.poll_research_list();
        if kinds(rows_of(&app))["held"] == ResearchKind::Track {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    panic!("the rows were not read again within 3s");
}

/// One run can end while another starts, and then as many run as before. The rows
/// are read again all the same.
#[tokio::test]
async fn test_the_list_reads_again_when_another_run_takes_the_place_of_one() {
    use codemason_app_core::research_progress::ResearchProgress;
    let scratch = Scratch::new("rescan-swap");
    let mut app: App = support::make_app();
    app.cwd_path = scratch.root.clone();
    app.open_research_list();
    settle(&mut app).await;
    app.begin_research_progress(ResearchProgress::new("first", "a topic"));
    app.rescan_research_list_after_runs();
    typed(&scratch, "first", "");
    if let Some(run) = app.research_progress.last_mut() {
        run.done = true;
    }
    app.begin_research_progress(ResearchProgress::new("second", "a topic"));
    app.rescan_research_list_after_runs();
    for _ in 0..600 {
        app.poll_research_list();
        if rows_of(&app).iter().any(|row| row.name == "first") {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    panic!("the finished run's item was not read within 3s");
}
