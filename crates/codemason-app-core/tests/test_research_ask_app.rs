//! Tests for `app::research_ask` (gap G4): the Ask notice's round trip, the
//! App's thread state, and the no-model refusal.

mod support;

use codemason_app_core::app::research_ask::{AskNotice, AskTurn, format_turn};
use codemason_types::event::Event;

fn turn(question: &str) -> AskTurn {
    AskTurn {
        question: question.to_string(),
        answer: "It was fast [#2].".to_string(),
        cited: vec![2, 9],
        unknown_citations: vec![9],
        covered: true,
        asked_at: chrono::Utc::now(),
    }
}

#[test]
fn test_research_ask_notice_round_trips() {
    let notice = AskNotice {
        root: std::path::PathBuf::from("/p/research"),
        name: "runtimes".to_string(),
        question: "q".to_string(),
        result: Ok(turn("q")),
    };
    assert_eq!(AskNotice::from_notice(&notice.to_notice()), Some(notice));
    assert_eq!(AskNotice::from_notice("plain"), None);
}

#[test]
fn test_research_ask_format_turn_warns_about_unknown_citations() {
    let text = format_turn("runtimes", &turn("How fast?"));
    assert!(text.contains("How fast?"));
    assert!(text.contains("[#9]"), "{text}");
    assert!(text.contains("Warning"), "{text}");
}

#[tokio::test]
async fn test_research_ask_answer_joins_the_loaded_thread_only() {
    let dir = crate::test_temp_dir().expect("temp dir");
    std::fs::create_dir_all(dir.path().join("research/runtimes")).expect("item");
    let mut app = support::make_app();
    app.cwd_path = dir.path().to_path_buf();
    app.research_ask_load("runtimes");
    assert_eq!(app.research_ask.turns, vec![]);

    // The loaded item, another item, and a same-named item of another
    // project: only the first joins the thread.
    let root = dir.path().join("research");
    let other_root = dir.path().join("other-project/research");
    for (root, name) in [
        (&root, "runtimes"),
        (&root, "other-item"),
        (&other_root, "runtimes"),
    ] {
        let notice = AskNotice {
            root: root.clone(),
            name: name.to_string(),
            question: "How fast?".to_string(),
            result: Ok(turn("How fast?")),
        };
        app.handle_event(Event::AgentNotice {
            session_id: String::new(),
            message: notice.to_notice(),
        })
        .await;
    }
    assert_eq!(app.research_ask.turns.len(), 1, "only the loaded item's");
    assert_eq!(app.research_ask.name, "runtimes");
    assert!(app.research_ask.pending.is_none());
}

#[tokio::test]
async fn test_research_ask_without_a_model_records_the_error() {
    let dir = crate::test_temp_dir().expect("temp dir");
    std::fs::create_dir_all(dir.path().join("research/runtimes")).expect("item");
    let mut app = support::make_app();
    app.cwd_path = dir.path().to_path_buf();
    app.session.selected_model = None;
    app.research_ask_from_menu("runtimes", "How fast?");
    let error = app.research_ask.error.clone().unwrap_or_default();
    assert!(error.contains("no model selected"), "{error}");
    assert!(app.research_ask.pending.is_none());
}

#[test]
fn test_research_ask_load_reads_the_thread_file() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let item = dir.path().join("research/runtimes");
    std::fs::create_dir_all(&item).expect("item");
    let line = serde_json::to_string(&turn("Saved?")).expect("json");
    std::fs::write(item.join("ASK.jsonl"), format!("{line}\nnot json\n")).expect("thread");
    let mut app = support::make_app();
    app.cwd_path = dir.path().to_path_buf();
    app.research_ask_load("runtimes");
    assert_eq!(app.research_ask.turns.len(), 1, "the bad line is skipped");
    assert_eq!(app.research_ask.turns[0].question, "Saved?");
}
