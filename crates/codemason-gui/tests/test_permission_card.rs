//! The permission card: where it is drawn, and that no request is answered that
//! nobody could see. What it shows and how it is answered in the transcript is in
//! `test_dialogs.rs`.

use codemason_agent::message::{Message, Role as Author};
use codemason_agent::permission::PermissionRequest;
use codemason_app_core::app::{App, PendingForceCleanup};
use codemason_app_core::message_blocks::PermissionDetails;
use codemason_gui::dialogs::permission::{ALLOW, ALLOW_ALWAYS, DENY};
use codemason_gui::dialogs::{ActiveDialog, active};
use codemason_gui::dock::PaneId;
use codemason_gui::palette::palette_for;
use codemason_gui::panels::messages::MessagesView;
use codemason_gui::panels::permission_card::{Pending, pending_ui};
use codemason_gui::panels::workflow_tab::workflow_tab_ui;
use codemason_gui::shell::Shell;
use craft_ui::docking::PanelState;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

#[path = "support/mod.rs"]
mod support;

/// A request with `id` that arrived after the message `anchor`.
fn request(id: &str, anchor: Option<&str>) -> PermissionRequest {
    PermissionRequest {
        id: id.to_string(),
        session_id: "session".to_string(),
        permission: "bash".to_string(),
        patterns: vec!["ls".to_string()],
        metadata: serde_json::json!({ "anchor": anchor }),
        tool_call_id: None,
    }
}

/// The window, with its tab `name` in front.
fn shell_at(name: &str) -> Harness<'static, Shell> {
    let mut app = support::make_app();
    app.session.session_id = Some("session".to_string());
    app.advance_permission_clock_for_tests(std::time::Duration::ZERO);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1200.0, 900.0))
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), Shell::new(app));
    harness.run_steps(4);
    let at = {
        let mut tabs = harness.query_all_by_role(Role::Tab);
        let is_it = |label: String| label.starts_with(name);
        let tab = tabs.find(|tab| tab.accesskit_node().label().is_some_and(is_it));
        tab.expect("the tab").rect().center()
    };
    harness.hover_at(at);
    harness.drag_at(at);
    harness.drop_at(at);
    harness.run_steps(4);
    harness
}

/// Whether `pane` is in front of its tab group.
fn is_front(harness: &Harness<'static, Shell>, pane: PaneId) -> bool {
    harness.state().layout().panel_state(&pane) == PanelState::Front
}

/// Ask for a permission in the session of the window.
fn ask(harness: &mut Harness<'static, Shell>) {
    let app = harness.state_mut().app_mut();
    app.session.permission_queue.push_back(request("one", None));
    harness.run_steps(4);
}

#[test]
fn test_permission_card_is_drawn_over_the_workflow_and_answers() {
    let mut harness = shell_at("Workflow");
    assert!(is_front(&harness, PaneId::Workflow));
    ask(&mut harness);
    assert!(is_front(&harness, PaneId::Workflow), "the tab stays");

    support::let_answer_delay_elapse(harness.state_mut().app_mut());
    harness.run_steps(4);
    harness.get_by_role_and_label(Role::Button, ALLOW).click();
    harness.run_steps(4);
    assert!(harness.state().app().session.permission_queue.is_empty());
    assert!(harness.query_by_label(ALLOW).is_none());
}

#[test]
fn test_permission_brings_a_covered_transcript_to_the_front() {
    let mut harness = shell_at("Session map");
    assert!(is_front(&harness, PaneId::SessionMap));
    ask(&mut harness);
    assert!(is_front(&harness, PaneId::Messages));
    assert!(harness.query_by_label(ALLOW).is_some());
}

/// A transcript of 60 messages, scrolled to its start.
fn long_transcript() -> Harness<'static, (App, MessagesView)> {
    let mut app = support::make_app();
    app.session.session_id = Some("session".to_string());
    app.advance_permission_clock_for_tests(std::time::Duration::ZERO);
    for nr in 0..60 {
        let text = format!("message {nr}\n\nmore\n\nand more");
        let message = Message::user_text("session", &text);
        app.session.messages.push(message);
    }
    assert!(
        app.session
            .messages
            .iter()
            .all(|it| it.role == Author::User)
    );
    let mut harness = Harness::builder()
        .with_size(egui::vec2(600.0, 400.0))
        .build_ui_state(
            |ui, (app, view): &mut (App, MessagesView)| {
                let palette = palette_for(app, ui.ctx());
                view.show(ui, app, &palette);
                view.apply_actions(ui.ctx(), app);
            },
            (app, MessagesView::default()),
        );
    harness.run_steps(4);
    harness.hover_at(egui::pos2(300.0, 200.0));
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, 100_000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run_steps(30);
    let is_at_start = harness
        .query_all_by_label_contains("message 0")
        .next()
        .is_some();
    assert!(is_at_start, "{:?}", harness.root());
    harness
}

/// Whether the card is inside the view.
fn card_in_view(harness: &Harness<'static, (App, MessagesView)>) -> bool {
    let view = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0));
    harness
        .query_by_label(ALLOW)
        .is_some_and(|button| view.contains_rect(button.rect()))
}

#[test]
fn test_permission_card_scrolls_into_view_when_it_comes() {
    for anchor in [30, 59] {
        let mut harness = long_transcript();
        let app = &mut harness.state_mut().0;
        let id = app.session.messages[anchor].id.clone();
        let request = request("one", Some(&id));
        app.session.permission_queue.push_back(request);
        harness.run_steps(6);
        assert!(card_in_view(&harness), "after message {anchor}");
    }
}

/// The height of a card is known only once it was drawn. Until then the transcript can
/// fit the view, and nothing would scroll to the answers of a tall one.
#[test]
fn test_a_tall_permission_card_shows_its_answers_when_it_comes() {
    for count in 1..8 {
        let mut app = support::make_app();
        app.session.session_id = Some("session".to_string());
        for nr in 0..count {
            let message = Message::user_text("session", format!("message {nr}"));
            app.session.messages.push(message);
        }
        let mut harness = Harness::builder()
            .with_size(egui::vec2(600.0, 400.0))
            .build_ui_state(
                |ui, (app, view): &mut (App, MessagesView)| {
                    let palette = palette_for(app, ui.ctx());
                    view.show(ui, app, &palette);
                    view.apply_actions(ui.ctx(), app);
                },
                (app, MessagesView::default()),
            );
        harness.run_steps(4);
        let app = &mut harness.state_mut().0;
        let last = app.session.messages.last().map(|it| it.id.clone());
        let mut asked = request("one", last.as_deref());
        let command = vec!["echo one line"; 30].join("\n");
        asked.metadata["tool_call"] =
            serde_json::json!({ "name": "bash", "input": { "command": command } });
        app.session.permission_queue.push_back(asked);
        harness.run_steps(10);
        assert!(card_in_view(&harness), "after {count} messages");
    }
}

#[test]
fn test_permission_out_of_view_does_not_start_its_answer_delay() {
    let mut harness = long_transcript();
    let app = &mut harness.state_mut().0;
    let id = app.session.messages[59].id.clone();
    app.session
        .permission_queue
        .push_back(request("one", Some(&id)));
    harness.run_steps(6);
    assert!(harness.state().0.session.permission_front.is_some());

    // As if it had not been drawn, with the card scrolled out of view.
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, 100_000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run_steps(30);
    assert!(!card_in_view(&harness));
    harness.state_mut().0.session.permission_front = None;
    harness.run_steps(4);
    support::let_answer_delay_elapse(&mut harness.state_mut().0);
    assert!(!harness.state().0.permission_answerable());
}

#[test]
fn test_another_question_waits_for_the_permission() {
    let mut app = support::make_app();
    app.session.pending_forcecleanup = Some(PendingForceCleanup {
        team_name: "alpha".to_string(),
        active_members: Vec::new(),
    });
    assert_eq!(active(&app), Some(ActiveDialog::ForceCleanup));
    app.session.permission_queue.push_back(request("one", None));
    assert_eq!(active(&app), None, "the card has the keys");
}

/// The card alone, `width` points wide, for a request with `details`.
fn card(width: f32, detail: &'static str, details: PermissionDetails) -> Harness<'static> {
    let app = support::make_app();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(width, 600.0))
        .build_ui(move |ui| {
            let palette = palette_for(&app, ui.ctx());
            let pending = Pending {
                permission: "bash",
                detail,
                details: &details,
                answerable: true,
            };
            let _ = pending_ui(ui, &palette, pending);
        });
    harness.run_steps(3);
    harness
}

#[test]
fn test_permission_answers_stay_inside_a_narrow_card() {
    let details = PermissionDetails::of(&request("one", None), std::path::Path::new("."), 1);
    let harness = card(220.0, "ls", details);
    for label in [ALLOW, ALLOW_ALWAYS, DENY] {
        let rect = harness.get_by_role_and_label(Role::Button, label).rect();
        assert!(
            rect.left() >= 0.0 && rect.right() <= 220.0,
            "{label}: {rect:?}"
        );
    }
}

#[test]
fn test_permission_card_writes_out_hidden_characters() {
    let mut asked = request("one", None);
    let without_preview = PermissionDetails::of(&asked, std::path::Path::new("."), 1);
    let harness = card(600.0, "detail\u{202e}x", without_preview);
    let shows = |harness: &Harness<'static>, text: &str| {
        harness.query_all_by_label_contains(text).next().is_some()
    };
    assert!(shows(&harness, r"detail\u{202e}x"));

    // Previews are kept by the id of the request.
    asked.id = "two".to_string();
    asked.metadata = serde_json::json!({ "tool_call": {
        "name": "bash",
        "input": { "command": "echo\u{202e}x" },
        "note": "note\u{202e}x",
    }});
    let details = PermissionDetails::of(&asked, std::path::Path::new("."), 1);
    let harness = card(600.0, "ls", details);
    assert!(shows(&harness, r"echo\u{202e}x"), "the command");
    assert!(shows(&harness, "notex"), "the note has none left");
}

/// The card of a long request in a short Workflow tab scrolls, so that its answers can
/// be reached.
#[test]
fn test_permission_answers_can_be_reached_in_a_short_workflow_tab() {
    let mut app = support::make_app();
    app.session.session_id = Some("session".to_string());
    let mut asked = request("one", None);
    asked.patterns = vec![vec!["a long target"; 200].join("\n")];
    app.session.permission_queue.push_back(asked);
    let size = egui::vec2(600.0, 220.0);
    let mut harness = Harness::builder().with_size(size).build_ui_state(
        |ui, app: &mut App| {
            let palette = palette_for(app, ui.ctx());
            workflow_tab_ui(ui, app, &palette);
        },
        app,
    );
    harness.run_steps(4);
    harness.hover_at(egui::pos2(300.0, 20.0));
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -100_000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run_steps(30);
    let view = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    for answer in [ALLOW, ALLOW_ALWAYS, DENY] {
        let button = harness.get_by_role_and_label(Role::Button, answer).rect();
        assert!(view.contains_rect(button), "{answer}: {button}");
    }
}
