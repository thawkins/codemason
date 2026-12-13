//! Gap G7: `/research extract` in the app.

mod support;

use codemason_app_core::app::App;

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
async fn test_research_extract_app_without_a_model_reports_why() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = support::make_app();
    app.session.session_id = Some("s1".to_string());
    app.cwd_path = dir.path().to_path_buf();
    app.session.selected_model = None;
    app.execute_slash_command("/research extract trial --column \"Dose: what dose\"")
        .await;
    assert_eq!(app.research_extract.name, "trial");
    assert!(
        app.research_extract
            .error
            .as_deref()
            .is_some_and(|e| e.contains("no model selected")),
        "{:?}",
        app.research_extract
    );
    assert_eq!(
        app.status,
        "research: could not extract a table from 'trial'"
    );
}

#[tokio::test]
async fn test_research_extract_app_needs_columns_or_rerun() {
    let mut app = support::make_app();
    app.session.session_id = Some("s1".to_string());
    app.execute_slash_command("/research extract trial").await;
    let text = joined_text(&app);
    assert!(text.contains("--rerun"), "{text}");
}
