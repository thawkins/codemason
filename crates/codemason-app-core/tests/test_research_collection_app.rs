//! Gap G6: `/research collection` and the create command's `--collection`.

mod support;

use codemason_app_core::app::App;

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
    assert_eq!(app.status, "research: create unknown collection");
    assert!(
        !dir.path().join("research/runtimes").exists(),
        "no run started"
    );
}
