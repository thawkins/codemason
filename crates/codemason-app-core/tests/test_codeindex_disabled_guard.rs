//! Tests for the disabled-index guard (spec graphCI, T-025, FR-016).
//!
//! FR-016: While the code index is disabled (not active), all graph
//! sub-commands shall print the same "not active" message as existing
//! `/codeindex` sub-commands and return without performing any work.
//!
//! The commands are driven through `App::execute_slash_command` with no index
//! attached, so the guard is checked by what the user sees rather than by
//! where it sits in the source (issue #67).

use codemason_app_core::app::App;
use codemason_app_core::status_text;

#[path = "support/mod.rs"]
mod support;

/// The core "not active" message text (without the warning prefix, which is
/// `[warn]` for the queries and an emoji for `graph build`).
const NOT_ACTIVE_MARKER: &str = "Code index is not active. Enable it first with `/codeindex on`";

/// An app with a live session and no code index.
fn app_without_index() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some("codeindex-disabled".to_string());
    app.code_index = None;
    app.code_index_enabled = false;
    app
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
async fn test_graph_subcommands_without_index_print_not_active() {
    for cmd in [
        "/codeindex godnodes",
        "/codeindex explain add_one",
        "/codeindex path add_one helper",
        "/codeindex communities",
        "/codeindex graph build",
        "/codeindex graph lang rust",
    ] {
        let mut app = app_without_index();
        app.execute_slash_command(cmd).await;
        assert_eq!(app.status, status_text::CODEINDEX_NOT_ACTIVE, "{cmd}");
        let text = last_message(&app);
        assert!(
            text.contains(NOT_ACTIVE_MARKER),
            "{cmd} must print the not-active message, got: {text}"
        );
    }
}

#[tokio::test]
async fn test_not_active_message_matches_existing_subcommands() {
    // FR-016: the graph commands print the SAME message as the older
    // sub-commands (`reindex`, `rebuild`).
    for cmd in ["/codeindex reindex", "/codeindex rebuild"] {
        let mut app = app_without_index();
        app.execute_slash_command(cmd).await;
        let text = last_message(&app);
        assert!(text.contains(NOT_ACTIVE_MARKER), "{cmd}: {text}");
    }
}
