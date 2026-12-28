//! Tests for the empty-graph guard message (spec graphCI, T-024, FR-015).
//!
//! FR-015: While the `graph_edges` table is empty (no graph has been built),
//! any graph query sub-command (`explain`, `path`, `communities`, `godnodes`)
//! shall print a message instructing the user to run `/codeindex graph build`
//! first.
//!
//! The commands are driven through `App::execute_slash_command` against an
//! attached in-memory index with no graph, so the guard is checked by what
//! the user sees rather than by where it sits in the source (issue #67).

use std::sync::Arc;

use codemason_app_core::app::App;
use codemason_app_core::status_text;
use codemason_codeindex::CodeIndex;
use codemason_codeindex::types::CodeIndexConfig;

#[path = "support/mod.rs"]
mod support;

/// The empty-graph guard message must instruct the user to run
/// `/codeindex graph build` (FR-015).
const GUARD_MESSAGE_MARKER: &str = "/codeindex graph build";

/// An app with a live session and an attached, empty in-memory index.
fn app_with_empty_index() -> (App, tempfile::TempDir) {
    let mut app = support::make_app();
    app.session.session_id = Some("codeindex-empty-graph".to_string());
    let dir = crate::test_temp_dir().expect("temp dir");
    let config = CodeIndexConfig {
        enabled: true,
        project_root: dir.path().to_path_buf(),
        index_dir: dir.path().join(".codemason/codeindex"),
        scan_config: codemason_codeindex::types::ScanConfig::default(),
    };
    let idx = Arc::new(CodeIndex::open_in_memory(&config).expect("in-memory code index"));
    assert_eq!(idx.graph_edge_count().expect("edge count"), 0);
    app.code_index = Some(idx);
    (app, dir)
}

/// Text of the most recent message in the message window.
fn last_message(app: &App) -> String {
    app.session
        .messages
        .last()
        .map(codemason_types::message::Message::text_content)
        .unwrap_or_default()
}

#[tokio::test]
async fn test_graph_queries_on_empty_graph_print_the_guard() {
    for (cmd, status) in [
        ("/codeindex godnodes", status_text::CODEINDEX_GODNODES_EMPTY),
        (
            "/codeindex explain add_one",
            status_text::CODEINDEX_EXPLAIN_EMPTY,
        ),
        (
            "/codeindex path add_one helper",
            status_text::CODEINDEX_PATH_EMPTY,
        ),
        (
            "/codeindex communities",
            status_text::CODEINDEX_COMMUNITIES_EMPTY,
        ),
    ] {
        let (mut app, _dir) = app_with_empty_index();
        app.execute_slash_command(cmd).await;
        assert_eq!(app.status, status, "{cmd}");
        let text = last_message(&app);
        assert!(
            text.contains("No graph data available") && text.contains(GUARD_MESSAGE_MARKER),
            "{cmd} must point at `/codeindex graph build`, got: {text}"
        );
    }
}

#[test]
fn test_graph_edge_count_method_exists_on_codeindex() {
    // The CodeIndex struct must expose a graph_edge_count() method for the
    // TUI guard to use.
    let lib_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../codemason-codeindex/src/lib.rs");
    let source = std::fs::read_to_string(lib_path).expect("read lib.rs");
    assert!(
        source.contains("pub fn graph_edge_count"),
        "CodeIndex must expose graph_edge_count() method"
    );
}
