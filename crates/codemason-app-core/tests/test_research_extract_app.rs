//! Gap G7: `/research extract` in the app.

mod support;

use codemason_app_core::app::App;
use codemason_app_core::status_text;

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
    assert_eq!(app.status, status_text::research_not_extracted("trial"));
}

#[tokio::test]
async fn test_research_extract_app_needs_columns_or_rerun() {
    let mut app = support::make_app();
    app.session.session_id = Some("s1".to_string());
    app.execute_slash_command("/research extract trial").await;
    let text = joined_text(&app);
    assert!(text.contains("--rerun"), "{text}");
}

/// Gap G7: Export CSV writes a loaded table under the item's `export/`
/// folder and records the path in the Table tab's state; with no table it
/// reports why.
#[tokio::test]
async fn test_research_extract_export_csv_writes_and_records_the_path() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = support::make_app();
    app.cwd_path = dir.path().to_path_buf();
    let root = dir.path().join("research");
    std::fs::create_dir_all(root.join("trial")).expect("item dir");
    app.research_extract_load("trial");
    app.research_extract_export_csv("trial");
    assert!(
        app.research_extract
            .error
            .as_deref()
            .is_some_and(|e| e.contains("no extracted table")),
        "{:?}",
        app.research_extract
    );
    std::fs::write(
        root.join("trial/TABLE.json"),
        r#"{"columns":[{"name":"Dose","instruction":"Dose"}],"rows":[
            {"source":1,"title":"A","url":"https://a.example",
             "cells":[{"value":"10 mg","quote":"10 mg","verified":true}]}]}"#,
    )
    .expect("table");
    app.research_extract_export_csv("trial");
    let csv = app.research_extract.csv.clone().expect("a path");
    assert!(csv.contains("export"), "{csv}");
    assert!(
        std::fs::read_to_string(&csv)
            .expect("csv")
            .contains("10 mg")
    );
    assert_eq!(app.research_extract.error, None);
}
