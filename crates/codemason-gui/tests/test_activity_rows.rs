//! Tests for activity rows and thinking blocks in the Messages pane: a
//! folded run of tool calls opens and closes, keeps its state while the
//! message streams, shows a spinner while a call runs; thinking follows
//! `/thinking-display`.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::message::{Message, MessagePart, Role, ToolCallState, ToolCallStatus};
use codemason_app_core::activity::RESULT_PREVIEW_MAX_LINES;
use codemason_app_core::app::App;
use codemason_app_core::transcript_prefs::{ThinkingDisplay, Verbosity};
use codemason_gui::palette::palette_for;
use codemason_gui::panels::messages::{
    ACTIVITY_RUNNING_LABEL, MessagesView, THINKING_LABEL, THINKING_MORE_LABEL, collapse_all,
    thinking_lines_label,
};
use egui::accesskit::Role as A11yRole;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

struct State {
    app: App,
    view: MessagesView,
}

fn harness(app: App) -> Harness<'static, State> {
    Harness::builder()
        .with_size(egui::vec2(800.0, 600.0))
        .with_max_steps(64)
        .build_ui_state(
            |ui, state: &mut State| {
                let palette = palette_for(&state.app, ui.ctx());
                state.view.show(ui, &mut state.app, &palette);
            },
            State {
                app,
                view: MessagesView::default(),
            },
        )
}

fn call(tool: &str, id: &str, status: ToolCallStatus) -> MessagePart {
    MessagePart::ToolCall {
        tool: tool.to_string(),
        call_id: id.to_string(),
        state: Box::new(ToolCallState {
            status,
            input: serde_json::json!({ "command": "ls", "file_path": "/p/a.rs" }),
            output: None,
            error: None,
            duration_ms: Some(10),
        }),
    }
}

fn reply(parts: Vec<MessagePart>) -> Message {
    Message::new("s1", Role::Assistant, parts)
}

fn expanded(harness: &Harness<'_, State>, label: &str) -> Option<bool> {
    harness
        .get_by_role_and_label(A11yRole::Button, label)
        .accesskit_node()
        .data()
        .is_expanded()
}

#[tokio::test]
async fn test_activity_row_is_a_collapsed_button_that_opens() {
    let mut app = support::make_app();
    app.session.messages = vec![reply(vec![
        call("read", "c1", ToolCallStatus::Completed),
        call("Bash", "c2", ToolCallStatus::Completed),
    ])];
    let mut harness = harness(app);
    harness.run();
    let label = "Read 1 file, ran 1 command";
    assert_eq!(expanded(&harness, label), Some(false));
    assert!(harness.query_by_label_contains("Bash: completed").is_none());

    harness
        .get_by_role_and_label(A11yRole::Button, label)
        .click();
    harness.run();
    assert_eq!(expanded(&harness, label), Some(true));
    harness.get_by_label_contains("Bash: completed");
    harness.get_by_label_contains("Read: completed");
}

#[tokio::test]
async fn test_activity_row_shows_a_spinner_while_a_call_runs() {
    let mut app = support::make_app();
    app.session.messages = vec![reply(vec![call("Bash", "c1", ToolCallStatus::Running)])];
    let mut harness = harness(app);
    harness.run();
    harness.get_by_role_and_label(A11yRole::ProgressIndicator, ACTIVITY_RUNNING_LABEL);
}

#[tokio::test]
async fn test_activity_row_stays_open_while_streaming() {
    let mut app = support::make_app();
    app.session.is_processing = true;
    app.session.messages = vec![reply(vec![call("read", "c1", ToolCallStatus::Completed)])];
    let mut harness = harness(app);
    harness.run();
    harness
        .get_by_role_and_label(A11yRole::Button, "Read 1 file")
        .click();
    harness.run();

    // The same message gains a call, as while it streams.
    {
        let msg = &mut harness.state_mut().app.session.messages[0];
        msg.parts
            .push(call("read", "c2", ToolCallStatus::Completed));
        msg.edit_seq += 1;
    }
    harness.state_mut().app.session.is_processing = false;
    harness.run();
    assert_eq!(expanded(&harness, "Read 2 files"), Some(true));
}

#[tokio::test]
async fn test_verbosity_high_shows_every_call_and_low_folds_them() {
    let mut app = support::make_app();
    app.session.messages = vec![reply(vec![call("Bash", "c1", ToolCallStatus::Completed)])];
    app.transcript_prefs.verbosity = Verbosity::High;
    let mut harness = harness(app);
    harness.run();
    harness.get_by_label_contains("Bash: completed");
    assert!(
        harness
            .query_by_role_and_label(A11yRole::Button, "Ran 1 command")
            .is_none()
    );

    harness.state_mut().app.transcript_prefs.verbosity = Verbosity::Low;
    harness.run();
    harness.get_by_role_and_label(A11yRole::Button, "Ran 1 command");
}

fn thinking_reply() -> Message {
    reply(vec![
        MessagePart::Reasoning {
            text: "weighing options".to_string(),
            signature: None,
        },
        MessagePart::Text {
            text: "Answer.".to_string(),
        },
    ])
}

#[tokio::test]
async fn test_thinking_block_follows_the_display_setting() {
    let mut app = support::make_app();
    // At high verbosity reasoning is its own block, not folded.
    app.transcript_prefs.verbosity = Verbosity::High;
    app.session.is_processing = true;
    app.session.messages = vec![thinking_reply()];
    let mut harness = harness(app);
    harness.run();
    // A short thought is open while the reply streams.
    assert_eq!(expanded(&harness, THINKING_LABEL), Some(true));
    harness.get_by_label_contains("weighing options");

    // And stays open once it completes.
    harness.state_mut().app.session.is_processing = false;
    harness.run();
    assert_eq!(expanded(&harness, THINKING_LABEL), Some(true));
    harness.get_by_label_contains("weighing options");

    harness.state_mut().app.transcript_prefs.thinking = ThinkingDisplay::Expanded;
    harness.run();
    harness.get_by_label_contains("weighing options");
    assert!(harness.query_by_label(THINKING_LABEL).is_none());

    harness.state_mut().app.transcript_prefs.thinking = ThinkingDisplay::Hidden;
    harness.run();
    assert!(
        harness
            .query_by_label_contains("weighing options")
            .is_none()
    );
    assert!(harness.query_by_label(THINKING_LABEL).is_none());
    harness.get_by_label("Answer.");
}

/// A finished `think` call whose thought is `thought`.
fn think_call(thought: &str) -> MessagePart {
    MessagePart::ToolCall {
        tool: "think".to_string(),
        call_id: "t1".to_string(),
        state: Box::new(ToolCallState {
            status: ToolCallStatus::Completed,
            input: serde_json::json!({ "thought": thought }),
            output: Some(serde_json::json!({ "thought": thought })),
            error: None,
            duration_ms: Some(1),
        }),
    }
}

#[tokio::test]
async fn test_think_call_follows_the_thinking_display() {
    let mut app = support::make_app();
    app.transcript_prefs.verbosity = Verbosity::High;
    app.transcript_prefs.thinking = ThinkingDisplay::Expanded;
    app.session.messages = vec![reply(vec![think_call("compare both paths")])];
    let mut harness = harness(app);
    harness.run();
    harness.get_by_label_contains("compare both paths");

    harness.state_mut().app.transcript_prefs.thinking = ThinkingDisplay::Hidden;
    harness.run();
    assert!(
        harness
            .query_by_label_contains("compare both paths")
            .is_none()
    );
    // The call itself is still shown.
    harness.get_by_label_contains("Think: completed");

    // Collapsed puts the one-line thought under a row, open.
    harness.state_mut().app.transcript_prefs.thinking = ThinkingDisplay::Collapsed;
    harness.run();
    assert_eq!(expanded(&harness, THINKING_LABEL), Some(true));
}

#[tokio::test]
async fn test_reasoning_only_groups_follow_the_thinking_display() {
    let mut app = support::make_app();
    // Medium folds reasoning into its own group.
    app.transcript_prefs.verbosity = Verbosity::Medium;
    app.transcript_prefs.thinking = ThinkingDisplay::Expanded;
    app.session.messages = vec![thinking_reply()];
    let mut harness = harness(app);
    harness.run();
    // Shown at once, with no closed "Thought" row in front of it.
    harness.get_by_label_contains("weighing options");
    assert!(
        harness
            .query_by_role_and_label(A11yRole::Button, "Thought")
            .is_none()
    );

    harness.state_mut().app.transcript_prefs.thinking = ThinkingDisplay::Hidden;
    harness.run();
    assert!(
        harness
            .query_by_label_contains("weighing options")
            .is_none()
    );
    assert!(
        harness
            .query_by_role_and_label(A11yRole::Button, "Thought")
            .is_none()
    );
    harness.get_by_label("Answer.");
}

#[tokio::test]
async fn test_collapse_all_closes_every_open_row() {
    let mut app = support::make_app();
    app.session.messages = vec![
        reply(vec![
            call("read", "c1", ToolCallStatus::Completed),
            call("Bash", "c2", ToolCallStatus::Completed),
        ]),
        reply(vec![call("Grep", "c3", ToolCallStatus::Completed)]),
    ];
    let mut harness = harness(app);
    harness.run();
    let first = "Read 1 file, ran 1 command";
    let second = "Ran 1 search";
    for label in [first, second] {
        harness
            .get_by_role_and_label(A11yRole::Button, label)
            .click();
        harness.run();
    }
    assert_eq!(expanded(&harness, first), Some(true));
    assert_eq!(expanded(&harness, second), Some(true));

    collapse_all(&harness.ctx);
    harness.run();
    assert_eq!(expanded(&harness, first), Some(false));
    assert_eq!(expanded(&harness, second), Some(false));
}

#[tokio::test]
async fn test_collapse_all_leaves_a_row_opened_afterwards_open() {
    let mut app = support::make_app();
    app.session.messages = vec![reply(vec![call("read", "c1", ToolCallStatus::Completed)])];
    let mut harness = harness(app);
    harness.run();
    let label = "Read 1 file";
    collapse_all(&harness.ctx);
    harness.run();
    assert_eq!(expanded(&harness, label), Some(false));

    // A row opened after the collapse-all stays open.
    harness
        .get_by_role_and_label(A11yRole::Button, label)
        .click();
    harness.run();
    assert_eq!(expanded(&harness, label), Some(true));
}

#[tokio::test]
async fn test_collapse_all_closes_thinking_rows() {
    let mut app = support::make_app();
    app.transcript_prefs.verbosity = Verbosity::High;
    app.session.messages = vec![thinking_reply()];
    let mut harness = harness(app);
    harness.run();
    // A short thought starts open.
    assert_eq!(expanded(&harness, THINKING_LABEL), Some(true));

    collapse_all(&harness.ctx);
    harness.run();
    assert_eq!(expanded(&harness, THINKING_LABEL), Some(false));
}

#[tokio::test]
async fn test_long_think_call_shows_a_five_line_preview_and_opens_from_more() {
    // Longer than the result preview's cap as well as the five-line preview,
    // so `more...` is proved to reach a thought the tool-result cap would
    // otherwise have cut: with a thought under the cap this test passes even
    // against a block already truncated upstream.
    let thought: String = (1..=RESULT_PREVIEW_MAX_LINES + 5)
        .map(|i| format!("idea {i}\n"))
        .collect();
    let mut app = support::make_app();
    app.transcript_prefs.verbosity = Verbosity::High;
    app.session.messages = vec![reply(vec![think_call(&thought)])];
    let mut harness = harness(app);
    harness.run();
    // Longer than the preview: closed, showing its first five lines and a
    // `more...` control, with the rest of the thought held back.
    assert_eq!(expanded(&harness, THINKING_LABEL), Some(false));
    harness.get_by_label(&thinking_lines_label(RESULT_PREVIEW_MAX_LINES + 5));
    harness.get_by_label_contains("idea 5");
    assert!(harness.query_by_label_contains("idea 6").is_none());
    // No truncation marker from the tool-result cap anywhere in the block.
    assert!(harness.query_by_label_contains("more lines").is_none());

    harness
        .get_by_role_and_label(A11yRole::Button, THINKING_MORE_LABEL)
        .click();
    harness.run();
    // Open: the whole thought, and no `more...` control under it.
    assert_eq!(expanded(&harness, THINKING_LABEL), Some(true));
    harness.get_by_label_contains(&format!("idea {}", RESULT_PREVIEW_MAX_LINES + 5));
    assert!(harness.query_by_label_contains("more lines").is_none());
    assert!(
        harness
            .query_by_role_and_label(A11yRole::Button, THINKING_MORE_LABEL)
            .is_none()
    );

    // Closing the row returns the block to the five-line preview.
    harness
        .get_by_role_and_label(A11yRole::Button, THINKING_LABEL)
        .click();
    harness.run();
    assert_eq!(expanded(&harness, THINKING_LABEL), Some(false));
    harness.get_by_label_contains("idea 5");
    assert!(
        harness
            .query_by_label_contains(&format!("idea {}", RESULT_PREVIEW_MAX_LINES + 5))
            .is_none()
    );
    harness.get_by_role_and_label(A11yRole::Button, THINKING_MORE_LABEL);
}

#[tokio::test]
async fn test_collapse_all_returns_a_long_thought_to_its_preview() {
    let mut app = support::make_app();
    app.transcript_prefs.verbosity = Verbosity::High;
    app.session.messages = vec![reply(vec![think_call(
        "idea one\nidea two\nidea three\nidea four\nidea five\nidea six",
    )])];
    let mut harness = harness(app);
    harness.run();
    harness
        .get_by_role_and_label(A11yRole::Button, THINKING_MORE_LABEL)
        .click();
    harness.run();
    harness.get_by_label_contains("idea six");

    collapse_all(&harness.ctx);
    harness.run();
    assert_eq!(expanded(&harness, THINKING_LABEL), Some(false));
    harness.get_by_label_contains("idea five");
    assert!(harness.query_by_label_contains("idea six").is_none());
    harness.get_by_role_and_label(A11yRole::Button, THINKING_MORE_LABEL);
}

#[tokio::test]
async fn test_think_call_expanded_shows_the_whole_thought_without_a_row() {
    // Longer than the result preview's cap, so this proves `/thinking-display
    // show` reaches a thought the cap would otherwise have cut.
    let thought: String = (1..=RESULT_PREVIEW_MAX_LINES + 5)
        .map(|i| format!("idea {i}\n"))
        .collect();
    let mut app = support::make_app();
    app.transcript_prefs.verbosity = Verbosity::High;
    app.transcript_prefs.thinking = ThinkingDisplay::Expanded;
    app.session.messages = vec![reply(vec![think_call(&thought)])];
    let mut harness = harness(app);
    harness.run();
    // Expanded means in full: nothing to cut, so no row and no `more...`.
    harness.get_by_label_contains(&format!("idea {}", RESULT_PREVIEW_MAX_LINES + 5));
    assert!(harness.query_by_label_contains("more lines").is_none());
    assert!(harness.query_by_label(THINKING_LABEL).is_none());
    assert!(
        harness
            .query_by_role_and_label(A11yRole::Button, THINKING_MORE_LABEL)
            .is_none()
    );
}

#[tokio::test]
async fn test_think_call_past_the_result_cap_opens_to_the_whole_thought() {
    // The transcript cuts an ordinary tool result at
    // `RESULT_PREVIEW_MAX_LINES`; a `think` call's thought is not cut, so
    // `more...` reaches its every line.
    let thought: String = (1..=RESULT_PREVIEW_MAX_LINES + 5)
        .map(|i| format!("idea {i}\n"))
        .collect();
    let mut app = support::make_app();
    app.transcript_prefs.verbosity = Verbosity::High;
    app.session.messages = vec![reply(vec![think_call(&thought)])];
    let mut harness = harness(app);
    harness.run();

    // Closed on its preview, with the rest of the thought held back.
    assert_eq!(expanded(&harness, THINKING_LABEL), Some(false));
    harness.get_by_role_and_label(A11yRole::Button, THINKING_MORE_LABEL);
    assert!(harness.query_by_label_contains("idea 6").is_none());
    assert!(harness.query_by_label_contains("more lines").is_none());

    harness
        .get_by_role_and_label(A11yRole::Button, THINKING_MORE_LABEL)
        .click();
    harness.run();
    // Open: the last line of the thought, with no truncation marker anywhere.
    harness.get_by_label_contains(&format!("idea {}", RESULT_PREVIEW_MAX_LINES + 5));
    assert!(harness.query_by_label_contains("more lines").is_none());
}

#[tokio::test]
async fn test_short_think_call_opens_with_its_line_count() {
    let mut app = support::make_app();
    app.transcript_prefs.verbosity = Verbosity::High;
    app.session.messages = vec![reply(vec![think_call("one idea\ntwo ideas\nthree ideas")])];
    let mut harness = harness(app);
    harness.run();
    // Three lines or fewer opens, on a finished reply too.
    assert_eq!(expanded(&harness, THINKING_LABEL), Some(true));
    harness.get_by_label_contains("three ideas");
    harness.get_by_label(&thinking_lines_label(3));
    assert!(
        harness
            .query_by_role_and_label(A11yRole::Button, THINKING_MORE_LABEL)
            .is_none()
    );
}
