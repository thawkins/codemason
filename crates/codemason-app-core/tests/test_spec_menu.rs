//! Tests for the Spec menu's backend (`codemason_app_core::app::spec_menu`)
//! and the App methods the window's Spec dialogs call.
//!
//! The spec index is read from a scratch `specs/` tree under `target/temp`,
//! never the repository, so the tests own every spec they assert on.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::spec_menu::{SpecEntry, spec_index, valid_spec_id};
use codemason_specs::spec::SpecStatus;

/// A scratch `specs/` root under `target/temp`, removed on drop.
///
/// # Arguments
///
/// * `name` - a unique suffix, so two tests never share a directory.
struct Scratch {
    root: std::path::PathBuf,
}

impl Scratch {
    /// An empty `specs/` root.
    fn new(name: &str) -> Self {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/temp")
            .join(format!("spec-menu-{name}-{}", std::process::id()))
            .join("specs");
        // A leftover from an interrupted run would otherwise leak into it.
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("specs root");
        Self { root }
    }

    /// Write `specs/<id>/SPEC.md` with a title and, when given, a status in
    /// its frontmatter.
    ///
    /// # Arguments
    ///
    /// * `id` - the spec identifier (its directory name).
    /// * `title` - the spec's H1.
    /// * `status` - the `status:` frontmatter value; `None` writes none, which
    ///   a spec reads as `draft`.
    fn spec(&self, id: &str, title: &str, status: Option<&str>) -> &Self {
        let dir = self.root.join(id);
        std::fs::create_dir_all(&dir).expect("spec dir");
        let frontmatter = status.map_or_else(String::new, |s| format!("---\nstatus: {s}\n---\n\n"));
        std::fs::write(dir.join("SPEC.md"), format!("{frontmatter}# {title}\n")).expect("SPEC.md");
        self
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.root.parent().unwrap_or(&self.root));
    }
}

/// Everything the App's transcript now holds, as one string.
///
/// `/spec list` renders its report as a table and marks the block with the
/// "From: /spec list" header; the report is not one plain string, so reading
/// every message is the way to assert on it.
fn transcript_text(app: &codemason_app_core::app::App) -> String {
    app.session
        .messages
        .iter()
        .map(|m| m.text_content())
        .collect::<Vec<_>>()
        .join("\n")
}

/// An App working in `dir`, with a session open.
fn app_in(dir: &std::path::Path) -> codemason_app_core::app::App {
    let mut app = support::make_app();
    app.session.session_id = Some("s".to_string());
    app.cwd_path = dir.to_path_buf();
    app.session.directory = dir.to_path_buf();
    app
}

#[test]
fn test_spec_index_lists_specs_by_id_with_status_and_title() {
    let scratch = Scratch::new("index");
    scratch
        .spec("zeta", "The zeta spec", Some("approved"))
        .spec("alpha", "The alpha spec", Some("in_progress"))
        .spec("plain", "No frontmatter", None);
    let specs = spec_index(&scratch.root);
    let ids: Vec<&str> = specs.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["alpha", "plain", "zeta"], "ordered by ID");
    assert_eq!(specs[0].status, SpecStatus::InProgress);
    assert_eq!(specs[0].title, "The alpha spec");
    assert_eq!(
        specs[1].status,
        SpecStatus::Draft,
        "no frontmatter is draft"
    );
    assert_eq!(specs[2].status, SpecStatus::Approved);
    assert_eq!(specs[0].hint(), "in_progress - The alpha spec");
}

#[test]
fn test_spec_index_skips_a_directory_without_a_readable_spec_md() {
    let scratch = Scratch::new("skip");
    scratch.spec("real", "A real spec", None);
    // A directory with no SPEC.md, and one whose id is not a valid spec ID.
    std::fs::create_dir_all(scratch.root.join("empty")).expect("empty dir");
    std::fs::create_dir_all(scratch.root.join("not a spec")).expect("invalid dir");
    std::fs::write(scratch.root.join("not a spec/SPEC.md"), "# nope\n").expect("SPEC.md");
    let ids: Vec<String> = spec_index(&scratch.root)
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(ids, ["real"]);
}

#[test]
fn test_spec_index_of_a_missing_root_is_empty() {
    let scratch = Scratch::new("missing");
    let missing = scratch.root.join("not-there");
    assert_eq!(spec_index(&missing), []);
}

#[test]
fn test_spec_entry_implementable_only_before_implemented() {
    let entry = |status| SpecEntry {
        id: "s".to_string(),
        status,
        title: "T".to_string(),
    };
    for status in [
        SpecStatus::Draft,
        SpecStatus::InReview,
        SpecStatus::Approved,
        SpecStatus::InProgress,
        SpecStatus::Archived,
    ] {
        assert!(entry(status).implementable(), "{status:?}");
    }
    // `/spec impl` refuses a closed spec, so the picker does not offer one.
    for status in [SpecStatus::Implemented, SpecStatus::Verified] {
        assert!(!entry(status).implementable(), "{status:?}");
    }
}

#[test]
fn test_spec_entry_hint_without_a_title_is_the_status() {
    let entry = SpecEntry {
        id: "s".to_string(),
        status: SpecStatus::Draft,
        title: String::new(),
    };
    assert_eq!(entry.hint(), "draft");
}

#[test]
fn test_valid_spec_id_is_the_spec_crates_rule() {
    assert!(valid_spec_id("websocket"));
    assert!(
        valid_spec_id("  payments-v2  "),
        "surrounding space is trimmed"
    );
    assert!(valid_spec_id("a_b-1"));
    assert!(!valid_spec_id(""));
    assert!(!valid_spec_id("   "));
    assert!(!valid_spec_id("has space"));
    assert!(!valid_spec_id("bad!id"));
    assert!(!valid_spec_id("../escape"));
}

// A multi-threaded runtime: the `/spec list` arm bridges its async manager
// with `block_in_place`, which panics on the default current-thread runtime
// (the same constraint the typed command has).
#[tokio::test(flavor = "multi_thread")]
async fn test_spec_list_from_menu_reports_the_table() {
    let scratch = Scratch::new("list");
    scratch.spec("websocket", "Real-time collaboration", Some("draft"));
    let mut app = app_in(scratch.root.parent().expect("project dir"));

    app.spec_list_from_menu().await;

    let text = transcript_text(&app);
    assert!(text.contains("websocket"), "{text}");
    assert!(text.contains("Real-time collaboration"), "{text}");
    assert!(text.contains("draft"), "{text}");
    assert!(app.status.contains("spec:"), "status: {}", app.status);
}

#[tokio::test(flavor = "multi_thread")]
async fn test_spec_list_from_menu_with_no_specs_says_so() {
    let scratch = Scratch::new("list-empty");
    let mut app = app_in(scratch.root.parent().expect("project dir"));

    app.spec_list_from_menu().await;

    let text = transcript_text(&app);
    assert!(text.contains("No specs found"), "{text}");
}
