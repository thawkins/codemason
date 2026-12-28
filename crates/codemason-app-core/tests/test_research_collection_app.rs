//! Gap G6: `/research collection` and the create command's `--collection`.

mod support;

use codemason_app_core::app::App;
use codemason_app_core::status_text;

fn app_in(dir: &std::path::Path) -> App {
    let mut app = support::make_app();
    app.session.session_id = Some("s1".to_string());
    app.cwd_path = dir.to_path_buf();
    app
}

fn joined_text(app: &App) -> String {
    app.session
        .messages
        .iter()
        .flat_map(|m| m.parts.iter())
        .filter_map(|p| match p {
            codemason_agent::message::MessagePart::Text { text } => Some(text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn test_research_collection_commands_create_show_and_list() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = app_in(dir.path());
    app.execute_slash_command("/research collection create science Prefer reviews")
        .await;
    app.execute_slash_command("/research collection show science")
        .await;
    app.execute_slash_command("/research collection list").await;
    let text = joined_text(&app);
    assert!(text.contains("Saved collection 'science'"), "{text}");
    assert!(text.contains("Instructions: Prefer reviews"), "{text}");
    assert!(text.contains("- science"), "{text}");
    assert_eq!(app.research_collections().len(), 1);
}

#[tokio::test]
async fn test_research_collection_unknown_collection_refuses_the_run() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = app_in(dir.path());
    app.execute_slash_command("/research create runtimes rust async --collection nosuch")
        .await;
    assert_eq!(app.status, status_text::RESEARCH_UNKNOWN_COLLECTION);
    assert!(
        !dir.path().join("research/runtimes").exists(),
        "no run started"
    );
}

/// PR 263 review: a move is refused while the item is held by a run, since
/// the run's last write would undo it. A claim stands in for the live run.
#[tokio::test]
async fn test_research_collection_move_refuses_a_running_item() {
    let dir = crate::test_temp_dir().expect("temp dir");
    std::fs::create_dir_all(dir.path().join("research/runtimes")).expect("item");
    let mut app = app_in(dir.path());
    app.execute_slash_command("/research collection create science Prefer reviews")
        .await;
    let held = codemason_research::run_claim::ItemRunClaim::try_claim(
        &dir.path().join("research"),
        "runtimes",
    )
    .expect("claim");
    app.execute_slash_command("/research move runtimes science")
        .await;
    let text = joined_text(&app);
    assert!(text.contains("Not moved."), "{text}");
    assert_eq!(app.status, status_text::research_not_moved("runtimes"));
    drop(held);
}
