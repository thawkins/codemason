//! Tests for the Spec menu's backend (`codemason_app_core::app::spec_menu`)
//! and the App methods the window's Spec dialogs call.
//!
//! The spec index is read from a scratch `specs/` tree under `target/temp`,
//! never the repository, so the tests own every spec they assert on.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::spec_menu::{SpecEntry, research_index, spec_index, valid_spec_id};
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

    /// Give `id` a `PLAN.md` holding one pending task, so `/spec impl` has
    /// something to run.
    ///
    /// # Arguments
    ///
    /// * `id` - the spec identifier.
    fn plan(&self, id: &str) -> &Self {
        std::fs::write(
            self.root.join(id).join("PLAN.md"),
            "## Tasks\n\n\
             | ID | Title | Requirement | Effort | Priority | Status | Dependencies |\n\
             |---|---|---|---|---|---|---|\n\
             | T-001 | Add the thing | FR-001 | S | Critical | pending | - |\n",
        )
        .expect("PLAN.md");
        self
    }

    /// The scratch tree's `research/` root, beside its `specs/` root.
    fn research_root(&self) -> std::path::PathBuf {
        self.root
            .parent()
            .map_or_else(|| self.root.join("research"), |tree| tree.join("research"))
    }

    /// Write `research/<name>/RESEARCH-<stamp>.md`, the report an item needs.
    ///
    /// # Arguments
    ///
    /// * `name` - the research item name (its directory name).
    fn research(&self, name: &str) -> &Self {
        let dir = self.research_root().join(name);
        std::fs::create_dir_all(&dir).expect("research item dir");
        std::fs::write(dir.join("RESEARCH-2025-02-14.md"), "# item\n").expect("RESEARCH file");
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
fn test_research_index_lists_the_items_a_spec_can_link_to() {
    let scratch = Scratch::new("research-index");
    scratch.research("zeta").research("alpha");
    let root = scratch.research_root();
    // A directory whose run never wrote a report, one whose name is not a
    // research name, and the templates directory are not items.
    for name in ["no-report", "Not_A_Name", "_templates"] {
        std::fs::create_dir_all(root.join(name)).expect("directory");
    }
    std::fs::write(root.join("_templates/t.md"), "# template\n").expect("template");
    assert_eq!(research_index(&root), ["alpha", "zeta"], "ordered by name");
}

#[test]
fn test_research_index_accepts_the_legacy_report_name() {
    let scratch = Scratch::new("research-legacy");
    let dir = scratch.research_root().join("legacy-item");
    std::fs::create_dir_all(&dir).expect("item dir");
    std::fs::write(dir.join("RESEARCH.md"), "# item\n").expect("RESEARCH.md");
    assert_eq!(research_index(&scratch.research_root()), ["legacy-item"]);
}

#[test]
fn test_research_index_of_a_missing_root_is_empty() {
    let scratch = Scratch::new("research-missing");
    let missing = scratch.research_root().join("not-there");
    assert_eq!(research_index(&missing), Vec::<String>::new());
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

// A second activation must open its own message, not append its table to the
// last row of the first one's: `force_new_message` is what a typed command's
// dispatcher sets before running it.
#[tokio::test(flavor = "multi_thread")]
async fn test_spec_list_from_menu_twice_starts_a_second_message() {
    let scratch = Scratch::new("list-twice");
    scratch.spec("websocket", "Real-time collaboration", Some("draft"));
    let mut app = app_in(scratch.root.parent().expect("project dir"));
    let before = app.session.messages.len();

    app.spec_list_from_menu().await;
    app.spec_list_from_menu().await;

    let rows = app.session.messages.len() - before;
    assert_eq!(rows, 2, "one message per activation, got {rows}");
    let last = app
        .session
        .messages
        .last()
        .expect("the second report")
        .text_content();
    assert!(
        last.starts_with("From: /spec list"),
        "the second report opens its own block: {last:?}"
    );
}

/// Mark the app as executing a turn, as a running processor does.
fn busy(app: &mut codemason_app_core::app::App) {
    app.session.is_processing = true;
}

// The menu calls `App::spec_create` directly, so it bypasses the queue in
// `run_or_queue_slash_command`: started mid-turn it would hand the session a
// second processor call and replace the running turn's cancellation flag.
#[tokio::test(flavor = "multi_thread")]
async fn test_spec_create_from_menu_is_refused_while_a_turn_runs() {
    let scratch = Scratch::new("create-busy");
    let mut app = app_in(scratch.root.parent().expect("project dir"));
    busy(&mut app);
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    app.session.cancel_flag = Some(flag.clone());
    let before = app.session.messages.len();

    app.spec_create_from_menu("websocket", "real-time collab", None, None)
        .await;

    // Nothing was submitted: no generation prompt, no new turn, and the
    // running turn keeps its own cancellation flag.
    assert!(
        std::sync::Arc::ptr_eq(app.session.cancel_flag.as_ref().expect("the flag"), &flag),
        "the running turn's cancellation flag was replaced"
    );
    let added: Vec<String> = app.session.messages[before..]
        .iter()
        .map(|m| m.text_content())
        .collect();
    assert_eq!(added.len(), 1, "one refusal message expected: {added:?}");
    assert!(added[0].starts_with("From: /spec create"), "{}", added[0]);
    assert!(added[0].contains("still executing"), "{}", added[0]);
    assert!(
        !added[0].contains("Generating specification"),
        "the generation started anyway: {}",
        added[0]
    );
    assert!(app.status.contains("deferred"), "status: {}", app.status);
}

// The same guard for `/spec impl`: its completion advances `spec_impl_state`,
// so a run started over a live turn could complete a task that turn never
// finished.
#[tokio::test(flavor = "multi_thread")]
async fn test_spec_impl_from_menu_is_refused_while_a_turn_runs() {
    let scratch = Scratch::new("impl-busy");
    scratch
        .spec("alpha", "The alpha spec", Some("approved"))
        .plan("alpha");
    let mut app = app_in(scratch.root.parent().expect("project dir"));
    busy(&mut app);
    let before = app.session.messages.len();

    app.spec_impl_from_menu("alpha").await;

    assert!(
        app.session.spec_impl_state.is_none(),
        "an implementation run was started mid-turn"
    );
    let added: Vec<String> = app.session.messages[before..]
        .iter()
        .map(|m| m.text_content())
        .collect();
    assert_eq!(added.len(), 1, "one refusal message expected: {added:?}");
    assert!(added[0].starts_with("From: /spec impl"), "{}", added[0]);
    assert!(added[0].contains("still executing"), "{}", added[0]);
    assert!(app.status.contains("deferred"), "status: {}", app.status);
}

// The refusal is only for a busy session: an idle one runs the action.
#[tokio::test(flavor = "multi_thread")]
async fn test_spec_create_from_menu_runs_when_the_session_is_idle() {
    let scratch = Scratch::new("create-idle");
    let mut app = app_in(scratch.root.parent().expect("project dir"));

    app.spec_create_from_menu("websocket", "real-time collab", None, None)
        .await;

    let text = transcript_text(&app);
    assert!(text.contains("Generating specification"), "{text}");
    assert!(!text.contains("still executing"), "{text}");
    assert!(app.session.is_processing, "the generation turn started");
}
