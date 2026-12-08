//! Tests for the Research menu's List backend: the rows
//! [`research_index`](codemason_app_core::app::research_menu::research_index)
//! reads for the dialog, and the App method that points it at the focused
//! session's `research/` root.
//!
//! The items are written into a scratch tree under `target/temp`, never the
//! repository, so each test owns everything it asserts on.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::App;
use codemason_app_core::app::research_menu::{ResearchRow, research_index};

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

#[test]
fn test_research_index_leaves_out_archived_reports_items_with_no_report_and_folders() {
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
    let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(
        names,
        ["kept"],
        "archived items are left out without --all, and a folder with no report is not an item"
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

#[test]
fn test_research_list_rows_reads_the_focused_sessions_research_root() {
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
    let rows = app.research_list_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name, "from-session");
    assert_eq!(rows[0].title, "From the session");
}
