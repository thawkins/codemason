//! Tests for the remaining GUI dialogs (Task 3.3b): the agent's question,
//! plan approval, the post-loop rollback offer, force-cleanup, the router
//! save, notice and `/db prune` confirmations, the `/loop` setup dialog, the
//! project properties dialog, the session menu, the input history and config
//! save pickers, and the run-cost banner.
//!
//! Every test drives the whole [`Shell`] frame, so the dialog dispatch, the
//! key router and app-core's key handling are exercised together. GUI
//! assertions use egui_kittest accessibility queries only (no snapshots).
//! Each test owns a tokio runtime that it does not enter while the harness
//! runs, because the shell drives `App::handle_key` with `Handle::block_on`.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod panel_rig;
#[path = "support/mod.rs"]
mod support;

use codemason_agent::event::Event;
use codemason_app_core::app::merge_it::{
    MERGE_IT_CONFIRM_TITLE, MERGE_IT_REFUSED_TITLE, merge_it_confirm_body,
};
use codemason_app_core::app::research_schedule::ResearchAlert;
use codemason_app_core::app::{
    App, ConfigSavePickerState, ContextAction, HistoryPickerState, LoopSetupField,
    ModelDownloadState, PendingForceCleanup, PlanApprovalState, PlanDecision, ProviderSetupStep,
    QUESTION_ANSWER_DELAY, RollbackOfferState, SelectionPane,
};
use codemason_app_core::geometry::Area;
use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::project_properties::{Choice, Field, ProjectProperties};
use codemason_app_core::session_menu::{MenuAction, MenuItem, MenuTarget, SessionMenu};
use codemason_app_core::status_text;
use codemason_gui::Shell;
use codemason_gui::dialogs::banner::{BANNER_LABEL, DISMISS_BANNER};
use codemason_gui::dialogs::confirm::{
    CANCEL as CONFIRM_CANCEL, COMPACT_DELETE, COMPACT_PRUNE_TITLE, FORCE_CLEANUP_TITLE,
    KEEP_CHANGES, MERGE_IT_CONFIRM_ACTION, NOTICE_OK, OVERWRITE, OVERWRITE_TITLE, PRUNE_DELETE,
    ROLL_BACK, ROLLBACK_TITLE, ROUTER_SAVE_TITLE, db_prune_title,
};
use codemason_gui::dialogs::context_menu::{CONTEXT_MENU_LABEL, item_label};
use codemason_gui::dialogs::loop_setup::{AGENTS_LABEL, CHECKPOINTS_LABEL, LOOP_TITLE, START};
use codemason_gui::dialogs::new_session::{
    BRANCH_LABEL, CANCEL as CANCEL_NEW_SESSION, CREATE, NAME_LABEL,
};
use codemason_gui::dialogs::pickers::{
    APPLY_THEME, CANCEL_THEME, CONFIG_SAVES_TITLE, ENTRIES_LABEL, HISTORY_TITLE, SELECT_ENTRY,
    THEME_TITLE,
};
use codemason_gui::dialogs::progress::DOWNLOAD_LABEL;
use codemason_gui::dialogs::properties::{
    BACKEND_LABEL, CANCEL, CHOICES_LABEL, DESCRIPTION_LABEL, MODEL_LABEL, SAVE, properties_title,
};
use codemason_gui::dialogs::rename::{
    CANCEL as RENAME_CANCEL, NAME_LABEL as RENAME_NAME_LABEL, SAVE as RENAME_SAVE, rename_title,
};
use codemason_gui::dialogs::research_alert::ALERT_LABEL;
use codemason_gui::dialogs::session_menu::SESSION_MENU_TITLE;
use codemason_gui::dialogs::{ActiveDialog, active};
use codemason_gui::keys::default_keymap;
use codemason_gui::panel_windows::viewport_id;
use codemason_gui::panels::log::LOG_LABEL;
use codemason_gui::panels::plan_widget::{PLAN_WAITING_LABEL, REJECT};
use codemason_gui::panels::prompt::{PROMPT_LABEL, prompt_id};
use codemason_gui::panels::question_widget::{
    AGENT_WAITING_LABEL, ANSWER_LABEL, DEFAULT_MARK, DISMISS, OPTIONS_LABEL, SELECT_OPTION, SUBMIT,
};
use codemason_gui::ribbon::{BAND_HEIGHT, TAB_HEIGHT, TITLE_STRIP_HEIGHT};
use codemason_gui::title_bar::CLOSE_LABEL;
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use tokio::sync::mpsc::UnboundedSender;

/// The session the tests' questions belong to.
const SESSION: &str = "session-dialogs-more";

/// A shell over `app` with sources attached, the sender of its agent-event
/// queue, and the runtime driving it.
fn rig(
    configure: impl FnOnce(&mut App),
) -> (
    tokio::runtime::Runtime,
    UnboundedSender<Event>,
    Harness<'static, Shell>,
) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        app.session.session_id = Some(SESSION.to_string());
        // The answer delay reads a frozen clock that only `wait_shown` moves.
        app.advance_permission_clock_for_tests(std::time::Duration::ZERO);
        configure(&mut app);
        app
    };
    let (events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(16);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let harness = Harness::builder()
        .with_size(egui::vec2(1000.0, 800.0))
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    (runtime, events_tx, harness)
}

/// The request the **Merge it** confirmation tests are about.
///
/// Its host can never have credentials, so the merge path answers with its alert
/// box instead of reaching a forge - which is what proves the dialog's button
/// reached app-core's merge rather than doing nothing.
fn merge_it_request() -> codemason_storage::SessionRequest {
    codemason_storage::SessionRequest {
        session_id: SESSION.to_string(),
        forge: "github".to_string(),
        host: "github.example.invalid".to_string(),
        repo: "owner/name".to_string(),
        number: 12,
        title: "Add the merge entry".to_string(),
        web_url: "https://github.example.invalid/owner/name/pull/12".to_string(),
        head_branch: "feature/merge-it".to_string(),
        state: "open".to_string(),
    }
}

/// The agent asks question `id` with `options` (free text when empty).
fn ask(events: &UnboundedSender<Event>, id: &str, options: &[&str]) {
    events
        .send(Event::QuestionRequested {
            session_id: SESSION.to_string(),
            request_id: id.to_string(),
            question: format!("Question {id}?"),
            options: options.iter().map(ToString::to_string).collect(),
            default_index: if options.is_empty() { None } else { Some(0) },
            secret: false,
        })
        .expect("send question");
}

/// The `(request_id, response)` of the `QuestionAnswered` events published
/// so far.
fn answers(bus: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    while let Ok(event) = bus.try_recv() {
        if let Event::QuestionAnswered {
            request_id,
            response,
            ..
        } = event
        {
            out.push((request_id, response));
        }
    }
    out
}

/// A press (or release) of `key` with no modifiers.
fn key_event(key: egui::Key, pressed: bool) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Press and release `key` with its typed text, as egui-winit sends them.
fn type_key(harness: &mut Harness<'static, Shell>, key: egui::Key, text: Option<&str>) {
    let input = harness.input_mut();
    input.events.push(key_event(key, true));
    if let Some(text) = text {
        input.events.push(egui::Event::Text(text.to_string()));
    }
    input.events.push(key_event(key, false));
    harness.run();
}

/// Click at `pos`: a press frame, then a release frame.
fn click_at(harness: &mut Harness<'static, Shell>, pos: egui::Pos2) {
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
    }
    harness.run();
}

/// A point a few points into `rect`'s text: past the field's own left padding,
/// so the click lands on a character rather than before the first one.
fn over_text(rect: egui::Rect, into_text: f32) -> egui::Pos2 {
    egui::pos2(
        rect.left() + 16.0 + into_text,
        rect.top() + rect.height() / 2.0,
    )
}

/// The middle of `rect`, for a click on a field whose text is not the point.
fn inside_rect(rect: egui::Rect) -> egui::Pos2 {
    rect.center()
}

/// Draw the pending question so app-core stamps its first-shown instant, then
/// move the frozen test clock past its own answer delay
/// (`QUESTION_ANSWER_DELAY`) and draw another frame, so the question can be
/// answered. Nothing sleeps.
fn wait_shown(harness: &mut Harness<'static, Shell>) {
    harness.run();
    harness
        .state_mut()
        .app_mut()
        .advance_permission_clock_for_tests(QUESTION_ANSWER_DELAY);
    harness.run();
}

/// Whether a dialog labelled `title` is drawn.
fn dialog_shown(harness: &Harness<'static, Shell>, title: &str) -> bool {
    harness
        .query_by_role_and_label(Role::Dialog, title)
        .is_some()
}

#[test]
fn test_a_pending_question_is_an_inline_widget_not_a_modal() {
    // Spec `userquestion` FR-001, FR-015: a pending question is drawn as a
    // block in the asking session's transcript, and the window stays
    // non-modal while it waits.
    let (_rt, events, mut harness) = rig(|app| {
        app.notice_open = true;
        app.notice_title = " Note ".to_string();
    });
    ask(&events, "q-1", &["red", "green", "blue"]);
    harness.run();
    wait_shown(&mut harness);

    // The widget is in the transcript.
    assert!(
        harness.query_by_label(AGENT_WAITING_LABEL).is_some(),
        "the transcript announces the agent is waiting"
    );
    assert!(harness.query_by_label("Question q-1?").is_some());
    assert_eq!(
        harness
            .get_by_role_and_label(Role::ListItem, "green")
            .accesskit_node()
            .is_selected(),
        Some(false),
        "a Tab stop: the unselected option row is a focusable list item"
    );
    // No question modal is up, so the dialog behind it still owns the keys.
    assert!(
        !dialog_shown(&harness, "Agent Question"),
        "no question modal is drawn"
    );
    assert_eq!(active(harness.state().app()), Some(ActiveDialog::Notice));
    assert!(dialog_shown(&harness, "Note"));
}

#[test]
fn test_question_keys_reach_the_prompt_and_a_click_answers() {
    // A pending question captures no key at window scope (FR-016, FR-027):
    // j and Down type and navigate nothing for the question, and a click is
    // how an option is chosen. The prompt behind the widget takes the typing.
    let (_rt, events, mut harness) = rig(|_| {});
    let mut bus = harness.state().app().event_bus.subscribe();
    ask(&events, "q-2", &["one", "two", "three"]);
    harness.run();
    wait_shown(&mut harness);

    type_key(&mut harness, egui::Key::J, Some("j"));
    type_key(&mut harness, egui::Key::ArrowDown, None);
    type_key(&mut harness, egui::Key::Enter, None);
    assert!(answers(&mut bus).is_empty(), "no key answers the question");
    let app = harness.state().app();
    assert_eq!(
        app.session.questions[0].selected_index, 0,
        "the keys moved no highlight"
    );
    assert_eq!(app.session.input, "j", "the prompt took the typing");

    harness.get_by_label("two").click();
    harness.run();
    harness.get_by_label(SELECT_OPTION).click();
    harness.run();

    assert_eq!(
        answers(&mut bus),
        vec![("q-2".to_string(), "two".to_string())]
    );
}

#[test]
fn test_question_free_text_typed_answer_and_enter_answers() {
    let (_rt, events, mut harness) = rig(|_| {});
    let mut bus = harness.state().app().event_bus.subscribe();
    ask(&events, "q-3", &[]);
    harness.run();
    wait_shown(&mut harness);

    harness.get_by_label(ANSWER_LABEL).focus();
    harness.run();
    type_key(&mut harness, egui::Key::H, Some("h"));
    type_key(&mut harness, egui::Key::I, Some("i"));
    // The draft belongs to the widget, in egui memory keyed by the request -
    // not to the prompt, which never saw the typing (FR-003, FR-016).
    assert_eq!(harness.state().app().session.input, "");
    // Enter in the focused field answers the question it belongs to (FR-023),
    // through app-core's one answer path.
    type_key(&mut harness, egui::Key::Enter, None);

    assert_eq!(
        answers(&mut bus),
        vec![("q-3".to_string(), "hi".to_string())]
    );
    let app = harness.state().app();
    assert!(app.session.questions.is_empty());
    assert_eq!(app.session.input, "", "the prompt behind it is untouched");
}

#[test]
fn test_question_free_text_accepts_paste_and_answers_with_it() {
    // The answer field is the widget's own single-line editor, so a paste is
    // applied by the editor and Submit answers with it, while the prompt
    // behind it takes nothing (FR-016, FR-027).
    let (_rt, events, mut harness) = rig(|_| {});
    let mut bus = harness.state().app().event_bus.subscribe();
    ask(&events, "q-4", &[]);
    harness.run();
    wait_shown(&mut harness);
    harness.get_by_label(ANSWER_LABEL).focus();
    harness.run();

    harness
        .input_mut()
        .events
        .push(egui::Event::Paste("from the clipboard".to_string()));
    harness.run();
    assert_eq!(harness.state().app().session.input, "");

    harness.get_by_label(SUBMIT).click();
    harness.run();
    assert_eq!(
        answers(&mut bus),
        vec![("q-4".to_string(), "from the clipboard".to_string())]
    );
}

#[test]
fn test_question_free_text_accepts_an_ime_commit_and_ignores_its_enter() {
    // Migrated from the retired free-text dialog (NFR-005): the answer field
    // is the same Material editor there and here, so a composition is applied
    // by the editor and the Enter that confirms a composed word belongs to the
    // input method rather than to the question (FR-016, FR-023, FR-027).
    let (_rt, events, mut harness) = rig(|_| {});
    let mut bus = harness.state().app().event_bus.subscribe();
    ask(&events, "q-13", &[]);
    harness.run();
    wait_shown(&mut harness);
    harness.get_by_label(ANSWER_LABEL).focus();
    harness.run();

    harness
        .input_mut()
        .events
        .push(egui::Event::Paste("from the clipboard ".to_string()));
    harness.run();
    // The Enter that confirms the composed word belongs to the input method.
    harness.input_mut().events.extend([
        egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "ni".to_string(),
            active_range_chars: None,
        }),
        key_event(egui::Key::Enter, true),
        key_event(egui::Key::Enter, false),
    ]);
    harness.run();
    let published = answers(&mut bus);
    assert!(
        published.is_empty(),
        "the IME Enter did not submit, but published {published:?}"
    );
    assert_eq!(
        harness.state().app().session.questions.len(),
        1,
        "the question is still pending"
    );

    harness
        .input_mut()
        .events
        .push(egui::Event::Ime(egui::ImeEvent::Commit("ni".to_string())));
    harness.run();
    type_key(&mut harness, egui::Key::Enter, None);

    assert_eq!(
        answers(&mut bus),
        vec![("q-13".to_string(), "from the clipboard ni".to_string())],
        "the committed composition is answered, not the marked text alone"
    );
}

#[test]
fn test_question_double_enter_answers_once() {
    // Two pending questions each keep their own answer-delay stamp, so the
    // Enter aimed at the first cannot answer the second unseen (FR-018).
    let (_rt, events, mut harness) = rig(|_| {});
    let mut bus = harness.state().app().event_bus.subscribe();
    ask(&events, "q-5", &["a", "b"]);
    ask(&events, "q-6", &["c", "d"]);
    harness.run();
    wait_shown(&mut harness);

    let input = harness.input_mut();
    for _ in 0..2 {
        input.events.push(key_event(egui::Key::Enter, true));
        input.events.push(key_event(egui::Key::Enter, false));
    }
    harness.run();
    // Both widgets are drawn and answerable; the first Select answers only the
    // question it belongs to.
    harness
        .get_all_by_label(SELECT_OPTION)
        .next()
        .unwrap()
        .click();
    harness.run();

    assert_eq!(
        answers(&mut bus),
        vec![("q-5".to_string(), "a".to_string())]
    );
    assert_eq!(
        harness
            .state()
            .app()
            .session
            .questions
            .first()
            .map(|q| q.id()),
        Some("q-6"),
        "the next question is not answered unseen"
    );
}

#[test]
fn test_question_options_are_a_material_list_with_the_default_marked() {
    let (_rt, events, mut harness) = rig(|_| {});
    ask(&events, "q-10", &["red", "green", "blue"]);
    harness.run();
    wait_shown(&mut harness);

    let list = harness
        .query_by_role_and_label(Role::List, OPTIONS_LABEL)
        .expect("the options are a Material list");
    assert!(list.rect().width() > 0.0);

    // The first option is the one app-core highlights and the default, so it
    // is the selected row and carries the default mark as its trailing text.
    let selected = harness.get_by_role_and_label(Role::ListItem, "red");
    assert_eq!(selected.accesskit_node().is_selected(), Some(true));
    assert_eq!(
        selected.accesskit_node().description().as_deref(),
        Some(DEFAULT_MARK),
        "the default option is marked"
    );
    for other in ["green", "blue"] {
        let row = harness.get_by_role_and_label(Role::ListItem, other);
        assert_ne!(row.accesskit_node().is_selected(), Some(true), "{other}");
        assert!(
            row.accesskit_node().description().is_none(),
            "{other} is not marked"
        );
    }
}

#[test]
fn test_question_options_and_buttons_are_disabled_until_answerable() {
    let (_rt, events, mut harness) = rig(|_| {});
    ask(&events, "q-11", &["yes", "no"]);
    harness.run();
    assert!(
        harness.query_by_label(AGENT_WAITING_LABEL).is_some(),
        "the widget is drawn before it can be answered"
    );
    assert!(
        harness
            .get_by_label(SELECT_OPTION)
            .accesskit_node()
            .is_disabled(),
        "Select waits for the question's own answer delay"
    );
    assert!(
        harness.get_by_label(DISMISS).accesskit_node().is_disabled(),
        "Dismiss waits too"
    );

    wait_shown(&mut harness);
    assert!(
        !harness
            .get_by_label(SELECT_OPTION)
            .accesskit_node()
            .is_disabled()
    );
    assert!(!harness.get_by_label(DISMISS).accesskit_node().is_disabled());
}

#[test]
fn test_question_free_text_answer_field_masks_a_secret_question() {
    let (_rt, events, mut harness) = rig(|_| {});
    events
        .send(Event::QuestionRequested {
            session_id: SESSION.to_string(),
            request_id: "q-12".to_string(),
            question: "Token?".to_string(),
            options: Vec::new(),
            default_index: None,
            secret: true,
        })
        .expect("send question");
    harness.run();
    wait_shown(&mut harness);
    // The password editor reports its role and never its text (FR-021).
    assert!(
        harness
            .query_by_role_and_label(Role::PasswordInput, ANSWER_LABEL)
            .is_some(),
        "a secret question masks its answer field"
    );
}

#[test]
fn test_rollback_dialog_asks_again_before_it_overwrites() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.session.pending_rollback = Some(RollbackOfferState {
            session_id: SESSION.to_string(),
            files: vec!["src/lib.rs".to_string(), "src/main.rs".to_string()],
            changed_while_paused: vec!["src/main.rs".to_string()],
            ..RollbackOfferState::default()
        });
    });
    harness.run();
    harness.get_by_label(ROLL_BACK).click();
    harness.run();
    assert!(dialog_shown(&harness, OVERWRITE_TITLE));
    assert!(harness.query_by_label("src/main.rs").is_some());
    assert!(harness.query_by_label("src/lib.rs").is_none());

    harness.get_by_label(CONFIRM_CANCEL).click();
    harness.run();
    assert!(dialog_shown(&harness, ROLLBACK_TITLE));

    harness.get_by_label(ROLL_BACK).click();
    harness.run();
    harness.get_by_label(OVERWRITE).click();
    harness.run();
    assert!(harness.state().app().session.pending_rollback.is_none());
}

#[test]
fn test_rollback_dialog_keep_changes_declines() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.session.pending_rollback = Some(RollbackOfferState {
            session_id: SESSION.to_string(),
            status: "budget_exhausted".to_string(),
            iterations: 7,
            diffstat: "2 files changed".to_string(),
            files: vec!["src/lib.rs".to_string()],
            ..RollbackOfferState::default()
        });
    });
    harness.run();
    assert!(dialog_shown(&harness, ROLLBACK_TITLE));
    assert!(harness.query_by_label("src/lib.rs").is_some());

    harness.get_by_label(KEEP_CHANGES).click();
    harness.run();

    let app = harness.state().app();
    assert!(app.session.pending_rollback.is_none());
    assert_eq!(app.status, status_text::ROLLBACK_DECLINED);
}

#[test]
fn test_a_pending_plan_is_an_inline_widget_not_a_modal() {
    // The plan is drawn where it was proposed, in the transcript of the
    // session that produced it, so the window stays non-modal while it waits
    // and a click on one of its four buttons is how it is decided.
    let (_rt, _events, mut harness) = rig(|app| {
        app.session.plan_approval_pending = Some(PlanApprovalState {
            plan_text: "Read the code".to_string(),
            anchor: None,
        });
    });
    harness.run();

    // The widget is in the transcript, with its body and its four actions.
    assert!(harness.query_by_label(PLAN_WAITING_LABEL).is_some());
    assert!(
        harness.query_by_label_contains("Read the code").is_some(),
        "the plan body is drawn in the card"
    );
    for (label, _, _) in codemason_gui::panels::plan_widget::BUTTONS {
        assert!(
            harness.query_by_label(label).is_some(),
            "the {label} button is drawn"
        );
    }
    // It is not a modal: no dialog owns the window while it waits.
    assert_eq!(active(harness.state().app()), None);

    // A click on Reject settles the plan: its widget gives way to its record,
    // and the decision is recorded.
    harness.get_by_label(REJECT).click();
    harness.run();
    let app = harness.state().app();
    assert!(app.session.plan_approval_pending.is_none());
    assert_eq!(
        app.session.settled_plans.last().map(|p| p.decision),
        Some(PlanDecision::Reject)
    );
}

#[test]
fn test_force_cleanup_dialog_esc_cancels() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.session.pending_forcecleanup = Some(PendingForceCleanup {
            team_name: "alpha".to_string(),
            active_members: vec!["builder".to_string()],
        });
    });
    harness.run();
    assert!(dialog_shown(&harness, FORCE_CLEANUP_TITLE));
    assert!(harness.query_by_label("Team: alpha").is_some());

    type_key(&mut harness, egui::Key::Escape, None);

    let app = harness.state().app();
    assert!(app.session.pending_forcecleanup.is_none());
    assert_eq!(app.status, status_text::FORCECLEANUP_CANCELLED);
}

#[test]
fn test_router_save_dialog_cancel_button() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.pending_router_save =
            Some(codemason_agent::provider::router_config::RouterConfig::default());
    });
    harness.run();
    assert!(dialog_shown(&harness, ROUTER_SAVE_TITLE));

    harness
        .get_by_label(codemason_gui::dialogs::confirm::CANCEL)
        .click();
    harness.run();

    let app = harness.state().app();
    assert!(app.pending_router_save.is_none());
    assert_eq!(app.status, status_text::ROUTER_SAVE_CANCELLED);
}

#[test]
fn test_notice_dialog_ok_closes() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.notice_open = true;
        app.notice_title = " Worktree missing ".to_string();
        app.notice_message = "The session's worktree no longer exists.".to_string();
        app.notice_detail = Some("/work/tree".to_string());
    });
    harness.run();
    assert!(dialog_shown(&harness, "Worktree missing"));
    assert!(harness.query_by_label("/work/tree").is_some());

    harness.get_by_label(NOTICE_OK).click();
    harness.run();
    assert!(!harness.state().app().notice_open);
}

#[test]
fn test_db_prune_dialog_no_cancels_and_keys_move_the_choice() {
    let (_rt, _events, mut harness) = rig(|app| app.open_db_prune_confirm(30));
    harness.run();
    assert!(dialog_shown(&harness, &db_prune_title(30)));

    type_key(&mut harness, egui::Key::ArrowLeft, None);
    assert!(harness.state().app().db_prune_confirm_is_yes());

    harness.get_by_label(CONFIRM_CANCEL).click();
    harness.run();
    let app = harness.state().app();
    assert!(!app.db_prune_confirm_open, "No cancels");
}

#[test]
fn test_db_prune_dialog_is_a_material_row_with_the_confirming_button_rightmost() {
    let (_rt, _events, mut harness) = rig(|app| app.open_db_prune_confirm(30));
    harness.run();
    assert!(dialog_shown(&harness, &db_prune_title(30)));

    // Both answers are Material buttons on one right-aligned row, and the
    // confirming one (Delete) sits to the right of the cancelling one (No).
    let confirm = harness
        .get_by_role_and_label(Role::Button, PRUNE_DELETE)
        .rect();
    let no = harness
        .get_by_role_and_label(Role::Button, CONFIRM_CANCEL)
        .rect();
    assert!(
        confirm.left() > no.right(),
        "Delete {confirm:?} should be right of No {no:?}"
    );

    // The confirming button still moves app-core's own cursor before acting,
    // so the two-option choice stays app-core's.
    assert!(!harness.state().app().db_prune_confirm_is_yes());
    harness.get_by_label(PRUNE_DELETE).click();
    harness.run();
    let app = harness.state().app();
    assert!(!app.db_prune_confirm_open, "Delete runs the prune");
    assert_eq!(app.status, status_text::db_pruned(0));
}

#[test]
fn test_compact_prune_dialog_no_cancels_and_yes_deletes() {
    let (_rt, _events, mut harness) = rig(|app| app.open_compact_prune_confirm());
    harness.run();
    assert!(dialog_shown(&harness, COMPACT_PRUNE_TITLE));

    harness.get_by_label(CONFIRM_CANCEL).click();
    harness.run();
    assert!(
        !harness.state().app().compact_prune_confirm_open,
        "No cancels"
    );

    harness.state_mut().app_mut().open_compact_prune_confirm();
    harness.run();
    type_key(&mut harness, egui::Key::ArrowLeft, None);
    assert!(harness.state().app().compact_prune_confirm_is_yes());
    harness.get_by_label(COMPACT_DELETE).click();
    harness.run();
    let app = harness.state().app();
    assert!(!app.compact_prune_confirm_open, "Delete all prunes");
    assert_eq!(app.status, status_text::compact_pruned(0));
}

#[test]
fn test_merge_it_dialog_asks_and_cancel_merges_nothing() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.open_merge_it_confirm(SESSION.to_string(), merge_it_request());
    });
    harness.run();
    assert!(dialog_shown(&harness, MERGE_IT_CONFIRM_TITLE));
    assert_eq!(
        active(harness.state().app()),
        Some(ActiveDialog::MergeItConfirm)
    );

    // The dialog names the request it is about, so the reader can tell what a
    // `Merge` would land. The wording is app-core's, so it is read from there
    // rather than copied: the body must reach the dialog unchanged.
    let body = merge_it_confirm_body(&merge_it_request());
    assert!(body.contains("PR #12"), "{body}");
    assert!(
        harness.query_by_label(&body).is_some(),
        "the dialog shows app-core's body: {body}"
    );

    harness.get_by_label(CONFIRM_CANCEL).click();
    harness.run();
    let app = harness.state().app();
    assert!(
        !app.merge_it_confirm_open(),
        "Cancel dismisses the question"
    );
    assert!(!app.notice_open, "cancelling is not a refusal");
    assert!(app.session.messages.is_empty(), "no turn was started");
}

#[test]
fn test_merge_it_dialog_merge_button_runs_the_merge() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.open_merge_it_confirm(SESSION.to_string(), merge_it_request());
    });
    harness.run();
    assert!(dialog_shown(&harness, MERGE_IT_CONFIRM_TITLE));
    assert!(
        !harness.state().app().merge_it_confirm_is_yes(),
        "Cancel is the default answer, so a stray Enter merges nothing"
    );

    // Merge moves app-core's own cursor to itself (Right) before it sends Enter,
    // so the two-option choice stays app-core's. The request's forge has no
    // credentials here, so the merge path answers with its alert box - which is
    // proof the button reached it.
    harness.get_by_label(MERGE_IT_CONFIRM_ACTION).click();
    harness.run();
    let app = harness.state().app();
    assert!(
        !app.merge_it_confirm_open(),
        "the answer closes the question"
    );
    assert!(app.notice_open, "the merge path answered: {:?}", app.status);
    assert_eq!(app.notice_title, MERGE_IT_REFUSED_TITLE);
}

#[test]
fn test_merge_it_dialog_cancel_survives_a_finishing_run() {
    // The run-cost banner dismisses itself on the next key, and it used to use up
    // the `Right` that a two-option dialog's buttons send to move the choice to
    // themselves. With `Merge` selected that left `Merge` selected, so the
    // `Enter` behind the `Right` merged - a click on `Cancel` that merged the
    // request it was cancelling.
    let (_rt, _events, mut harness) = rig(|app| {
        app.open_merge_it_confirm(SESSION.to_string(), merge_it_request());
    });
    harness.run();
    // Put the choice on Merge, then let a run finish while the question is up.
    harness.state_mut().app_mut().merge_it_confirm_toggle();
    harness.state_mut().app_mut().session.run_cost_banner = Some("run complete".to_string());
    harness.state_mut().app_mut().session.run_cost_banner_at = Some(std::time::Instant::now());
    harness.run();
    assert!(
        harness.state().app().merge_it_confirm_is_yes(),
        "Merge is selected, which is when Cancel has to move the choice"
    );

    harness.get_by_label(CONFIRM_CANCEL).click();
    harness.run();

    let app = harness.state().app();
    assert!(
        !app.merge_it_confirm_open(),
        "Cancel dismisses the question"
    );
    assert!(
        !app.notice_open,
        "Cancel must not run the merge path: {:?}",
        app.status
    );
    assert_eq!(app.input_queue_len(), 0, "nothing was queued");
}

#[test]
fn test_loop_dialog_rejects_empty_goal() {
    let (_rt, _events, mut harness) = rig(codemason_app_core::app::open_loop_setup);
    harness.run();
    assert!(dialog_shown(&harness, LOOP_TITLE));

    harness.get_by_label(START).click();
    harness.run();

    let app = harness.state().app();
    let error = app.loop_setup.as_ref().and_then(|s| s.error.clone());
    assert!(
        error.as_deref().is_some_and(|e| e.contains("goal")),
        "the dialog stays open with the error: {error:?}"
    );
    assert!(dialog_shown(&harness, LOOP_TITLE));
    assert!(
        harness
            .query_by_label_contains("missing field: goal")
            .is_some()
    );
}

#[test]
fn test_loop_dialog_typing_fills_the_goal_and_esc_keeps_the_draft() {
    let (_rt, _events, mut harness) = rig(codemason_app_core::app::open_loop_setup);
    harness.run();

    type_key(&mut harness, egui::Key::Tab, None);
    type_key(&mut harness, egui::Key::G, Some("g"));
    type_key(&mut harness, egui::Key::O, Some("o"));
    let goal = harness
        .state()
        .app()
        .loop_setup
        .as_ref()
        .map(|s| s.goal_field.text().to_string());
    assert_eq!(goal.as_deref(), Some("go"));

    type_key(&mut harness, egui::Key::Escape, None);
    let app = harness.state().app();
    assert!(app.loop_setup.is_none());
    assert!(app.loop_setup_draft.is_some(), "Esc keeps the values");
    assert_eq!(app.session.input, "");
}

#[test]
fn test_loop_dialog_draws_material_fields_a_list_and_a_chip() {
    let (_rt, _events, mut harness) = rig(codemason_app_core::app::open_loop_setup);
    harness.run();
    assert!(dialog_shown(&harness, LOOP_TITLE));

    // The seven key-driven fields are read-only Material fields whose value
    // is the App's buffer; the goal starts empty and `max steps` carries the
    // config default.
    assert_eq!(
        harness.get_by_label("goal").value().as_deref(),
        Some(""),
        "the goal is an outlined field showing the App's buffer"
    );
    assert_eq!(
        harness.get_by_label("max steps").value().as_deref(),
        Some("512"),
        "the config default is shown, not a second editor"
    );

    // The agent picker is a labelled Material list; app-core's selected
    // agent is the selected row.
    harness.get_by_role_and_label(Role::List, AGENTS_LABEL);
    let (selected_name, _) = harness
        .state()
        .app()
        .loop_setup
        .as_ref()
        .and_then(|s| s.agents.get(s.selected_agent).cloned())
        .expect("the dialog has agents");
    let row = harness.get_by_role_and_label(Role::ListItem, &selected_name);
    assert_eq!(row.accesskit_node().is_selected(), Some(true));

    // The checkpoints switch is a filter chip reporting its own state.
    let chip = harness.get_by_label(CHECKPOINTS_LABEL);
    assert_eq!(
        chip.accesskit_node().toggled(),
        Some(egui::accesskit::Toggled::True),
        "checkpoints default on"
    );
}

#[test]
fn test_loop_dialog_chip_toggles_checkpoints_through_app_core() {
    let (_rt, _events, mut harness) = rig(codemason_app_core::app::open_loop_setup);
    harness.run();
    let checkpoints = |harness: &Harness<'static, Shell>| {
        harness
            .state()
            .app()
            .loop_setup
            .as_ref()
            .map(|s| s.checkpoints)
    };
    assert_eq!(checkpoints(&harness), Some(true));

    harness.get_by_label(CHECKPOINTS_LABEL).click();
    harness.run();

    assert_eq!(
        checkpoints(&harness),
        Some(false),
        "a click sends Space, so app-core toggles it"
    );
    assert_eq!(
        harness
            .state()
            .app()
            .loop_setup
            .as_ref()
            .map(|s| s.active_field),
        Some(LoopSetupField::Checkpoints),
        "the click moves the active field to the chip first"
    );
}

#[test]
fn test_loop_dialog_agent_row_click_moves_the_highlight_only() {
    let (_rt, _events, mut harness) = rig(|app| {
        codemason_app_core::app::open_loop_setup(app);
        if let Some(state) = app.loop_setup.as_mut() {
            state.selected_agent = 0;
        }
    });
    harness.run();
    let names: Vec<String> = harness
        .state()
        .app()
        .loop_setup
        .as_ref()
        .map(|s| s.agents.iter().map(|(name, _)| name.clone()).collect())
        .unwrap_or_default();
    assert!(names.len() > 1, "the roster has a second agent: {names:?}");

    harness
        .get_by_role_and_label(Role::ListItem, &names[1])
        .click();
    harness.run();

    let app = harness.state().app();
    let state = app.loop_setup.as_ref().expect("the dialog stays open");
    assert_eq!(state.selected_agent, 1, "the click moves the highlight");
    assert!(state.error.is_none(), "and starts nothing");
}

/// An open properties dialog for project `demo`.
fn properties() -> ProjectProperties {
    let global = |label: &str| Choice {
        label: label.to_string(),
        value: None,
        enabled: true,
    };
    ProjectProperties {
        project_id: "p-1".to_string(),
        project_name: "demo".to_string(),
        description: codemason_app_core::input_field::InputField::new(),
        backends: vec![global("Global (local)")],
        backend: 0,
        models: vec![global("Global (none)")],
        model: 0,
        focus: Field::Description,
        list: None,
        error: None,
        area: Area::default(),
    }
}

#[test]
fn test_properties_dialog_typing_paste_and_esc() {
    let (_rt, _events, mut harness) = rig(|app| app.sidebar.properties = Some(properties()));
    harness.run();
    assert!(dialog_shown(&harness, &properties_title("demo")));

    type_key(&mut harness, egui::Key::X, Some("x"));
    harness
        .input_mut()
        .events
        .push(egui::Event::Paste("yz".to_string()));
    harness.run();
    let description = harness
        .state()
        .app()
        .sidebar
        .properties
        .as_ref()
        .map(|p| p.description.text().to_string());
    assert_eq!(description.as_deref(), Some("xyz"));
    assert_eq!(harness.state().app().session.input, "", "not the prompt");

    type_key(&mut harness, egui::Key::Escape, None);
    assert!(harness.state().app().sidebar.properties.is_none());
}

/// A right-to-left drag in the description selects a reversed range; typing over
/// it must replace exactly the selected characters, not panic.
#[test]
fn test_properties_dialog_typing_over_a_reversed_selection_replaces_it() {
    let (_rt, _events, mut harness) = rig(|app| {
        let mut dialog = properties();
        dialog.description = codemason_app_core::input_field::InputField::with_text("hello");
        // A drag from `l` back to `e`: the caret is the lower end, the anchor
        // the higher one, as an egui editor reports a backward selection.
        dialog.description.set_selection(4, 1);
        app.sidebar.properties = Some(dialog);
    });
    harness.run();
    assert!(dialog_shown(&harness, &properties_title("demo")));

    type_key(&mut harness, egui::Key::X, Some("x"));
    let description = harness
        .state()
        .app()
        .sidebar
        .properties
        .as_ref()
        .map(|p| p.description.text().to_string());
    assert_eq!(
        description.as_deref(),
        Some("hxo"),
        "the reversed selection was replaced, not reversed to a panic"
    );
}

#[test]
fn test_properties_dialog_draws_material_fields_with_their_values() {
    let (_rt, _events, mut harness) = rig(|app| app.sidebar.properties = Some(properties()));
    harness.run();
    assert!(dialog_shown(&harness, &properties_title("demo")));
    assert_eq!(
        harness.get_by_label(DESCRIPTION_LABEL).value().as_deref(),
        Some(""),
        "the description is an outlined field"
    );
    assert_eq!(
        harness.get_by_label(BACKEND_LABEL).value().as_deref(),
        Some("Global (local)")
    );
    assert_eq!(
        harness.get_by_label(MODEL_LABEL).value().as_deref(),
        Some("Global (none)")
    );
    // The description is the focused field, so typing reaches it.
    type_key(&mut harness, egui::Key::X, Some("x"));
    assert_eq!(
        harness.get_by_label(DESCRIPTION_LABEL).value().as_deref(),
        Some("x"),
        "the focused field shows what was typed"
    );
}

#[test]
fn test_properties_dialog_choice_list_is_a_material_list_and_click_picks() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.sidebar.properties = Some(ProjectProperties {
            backends: vec![
                Choice {
                    label: "Global (local)".to_string(),
                    value: None,
                    enabled: true,
                },
                Choice {
                    label: "remote (not configured)".to_string(),
                    value: Some("remote".to_string()),
                    enabled: false,
                },
            ],
            ..properties()
        });
    });
    harness.run();
    // No list until Space opens the focused (description) field's list; the
    // backend's opens once Tab moves there.
    assert!(
        harness
            .query_by_role_and_label(Role::List, CHOICES_LABEL)
            .is_none()
    );
    type_key(&mut harness, egui::Key::Tab, None);
    type_key(&mut harness, egui::Key::Space, Some(" "));
    let list = harness
        .query_by_role_and_label(Role::List, CHOICES_LABEL)
        .expect("the open choice list is a Material list");
    assert!(list.rect().width() > 0.0);

    // The disabled entry is drawn but does nothing; the enabled one picks.
    let disabled = harness.get_by_label("remote (not configured)");
    assert!(
        disabled.accesskit_node().is_disabled(),
        "a backend that cannot run is greyed"
    );
    disabled.click();
    harness.run();
    assert_eq!(
        harness
            .state()
            .app()
            .sidebar
            .properties
            .as_ref()
            .map(|p| p.backend),
        Some(0),
        "a disabled entry does not pick"
    );
    harness.get_by_label("Global (local)").click();
    harness.run();
    let app = harness.state().app();
    assert_eq!(
        app.sidebar.properties.as_ref().map(|p| p.backend),
        Some(0),
        "picking Global keeps the stored choice"
    );
}

#[test]
fn test_properties_dialog_material_buttons_save_and_cancel() {
    let (_rt, _events, mut harness) = rig(|app| app.sidebar.properties = Some(properties()));
    harness.run();
    type_key(&mut harness, egui::Key::X, Some("x"));
    harness.get_by_label(CANCEL).click();
    harness.run();
    assert!(
        harness.state().app().sidebar.properties.is_none(),
        "Cancel sends Esc"
    );

    let (_rt, _events, mut harness) = rig(|app| app.sidebar.properties = Some(properties()));
    harness.run();
    harness.get_by_label(SAVE).click();
    harness.run();
    // Save sends Enter, which is app-core's own save and close.
    let app = harness.state().app();
    assert!(app.sidebar.properties.is_none(), "Save sends Enter");
    let saved = properties();
    assert_eq!(
        app.status,
        status_text::project_saved(
            "demo",
            &saved.backends[saved.backend].label,
            &saved.models[saved.model].label
        ),
        "the status names what was saved"
    );
}

/// A session menu over the multi-selection with one item.
fn selection_menu() -> SessionMenu {
    SessionMenu {
        target: MenuTarget::Selection,
        row_y: 0,
        items: vec![MenuItem {
            label: "Clear selection".to_string(),
            accel: Some('c'),
            action: MenuAction::ClearSelection,
            group: 0,
            danger: false,
            enabled: true,
        }],
        cursor: 0,
        area: Area::default(),
        scroll: 0,
        submenu: None,
    }
}

#[test]
fn test_session_menu_click_runs_the_item() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.sidebar.selected.insert("s-a".to_string());
        app.sidebar.menu = Some(selection_menu());
    });
    harness.run();
    assert!(
        harness
            .query_by_role_and_label(Role::Menu, SESSION_MENU_TITLE)
            .is_some()
    );

    harness.get_by_label("Clear selection").click();
    harness.run();

    let app = harness.state().app();
    assert!(app.sidebar.menu.is_none());
    assert!(app.sidebar.selected.is_empty());
}

#[test]
fn test_session_menu_typing_never_reaches_the_prompt() {
    let (_rt, _events, mut harness) = rig(|app| app.sidebar.menu = Some(selection_menu()));
    harness
        .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
        .focus();
    harness.run();

    type_key(&mut harness, egui::Key::Z, Some("z"));
    assert_eq!(harness.state().app().session.input, "");
    type_key(&mut harness, egui::Key::Escape, None);
    assert!(harness.state().app().sidebar.menu.is_none());
}

#[test]
fn test_history_picker_click_and_select_fills_the_prompt() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.history_picker = Some(HistoryPickerState {
            entries: vec!["newest".to_string(), "older".to_string()],
            selected: 0,
            scroll_offset: 0,
        });
    });
    harness.run();
    assert!(dialog_shown(&harness, HISTORY_TITLE));

    // The entries are a Material list of list items, the highlight marked
    // as the selected row.
    harness.get_by_role_and_label(Role::List, ENTRIES_LABEL);
    let rows = harness.get_all_by_role(Role::ListItem).count();
    assert_eq!(rows, 2, "one list item per entry");
    assert_eq!(
        harness
            .get_by_role_and_label(Role::ListItem, "newest")
            .accesskit_node()
            .is_selected(),
        Some(true)
    );

    harness.get_by_label("older").click();
    harness.run();
    harness.get_by_label(SELECT_ENTRY).click();
    harness.run();

    let app = harness.state().app();
    assert!(app.history_picker.is_none());
    assert_eq!(app.session.input, "older");
}

/// A rig whose App has the built-in theme catalog, the `system` theme and
/// the theme picker open.
fn theme_picker_rig() -> (
    tokio::runtime::Runtime,
    UnboundedSender<Event>,
    Harness<'static, Shell>,
) {
    rig(|app| {
        app.themes = codemason_app_core::theme_tokens::ThemeCatalog::builtin();
        app.theme = codemason_app_core::theme_tokens::ThemeSelection::System;
        app.open_theme_picker();
    })
}

/// The built-in theme `name` as a selection.
fn theme_named(name: &str) -> codemason_app_core::theme_tokens::ThemeSelection {
    codemason_app_core::theme_tokens::ThemeSelection::Named(name.to_string())
}

/// The egui visuals of the built-in theme `name`.
fn theme_visuals(name: &str) -> egui::Visuals {
    let themes = codemason_app_core::theme_tokens::ThemeCatalog::builtin();
    codemason_gui::theme::visuals_for(&themes.get(name).expect("built-in theme"))
}

#[test]
fn test_theme_picker_previews_on_click_and_cancel_restores() {
    let _config = support::scratch_config_target();
    let (_rt, _events, mut harness) = theme_picker_rig();
    harness.run();
    assert!(dialog_shown(&harness, THEME_TITLE));

    // A click on an entry previews that theme at once.
    harness.get_by_label("nord").click();
    harness.run();
    assert_eq!(harness.state().app().theme, theme_named("nord"));
    assert_eq!(harness.ctx.global_style().visuals, theme_visuals("nord"));
    assert!(harness.state().app().theme_picker.is_some());

    // Cancel restores the theme the picker opened on.
    harness.get_by_label(CANCEL_THEME).click();
    harness.run();
    let app = harness.state().app();
    assert_eq!(
        app.theme,
        codemason_app_core::theme_tokens::ThemeSelection::System
    );
    assert!(app.theme_picker.is_none());
    assert_eq!(
        harness.ctx.global_style().visuals,
        theme_visuals("codemason-dark")
    );
}

#[test]
fn test_theme_picker_keys_preview_and_apply_keeps_the_theme() {
    let _config = support::scratch_config_target();
    let (_rt, _events, mut harness) = theme_picker_rig();
    harness.run();

    // Down moves the highlight from `system` to the first theme.
    type_key(&mut harness, egui::Key::ArrowDown, None);
    assert_eq!(harness.state().app().theme, theme_named("codemason-dark"));

    harness.get_by_label("codemason-light").click();
    harness.run();
    harness.get_by_label(APPLY_THEME).click();
    harness.run();
    let app = harness.state().app();
    assert_eq!(app.theme, theme_named("codemason-light"));
    assert!(app.theme_picker.is_none());
    assert_eq!(
        harness.ctx.global_style().visuals,
        theme_visuals("codemason-light")
    );
}

#[test]
fn test_theme_picker_e_opens_the_editor_on_the_highlighted_theme() {
    let _config = support::scratch_config_target();
    let (_rt, _events, mut harness) = theme_picker_rig();
    harness.run();

    // On `system` (row 0) `e` opens nothing: that row has no colours and
    // draws no edit button either.
    type_key(&mut harness, egui::Key::E, None);
    assert!(
        harness.state().app().theme_editor.is_none(),
        "the system row has no colours to edit"
    );

    // Down moves to the first theme; `e` then opens the editor on it, the
    // keyboard equivalent of that row's edit button.
    type_key(&mut harness, egui::Key::ArrowDown, None);
    let highlighted = harness.state().app().theme.display_name().to_string();
    type_key(&mut harness, egui::Key::E, None);
    let app = harness.state().app();
    let editor = app.theme_editor.as_ref().expect("e opens the editor");
    assert_eq!(
        editor.name, highlighted,
        "the editor opens on the shown theme"
    );
}

#[test]
fn test_config_save_picker_esc_cancels() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.config_save_picker = Some(ConfigSavePickerState {
            entries: vec![std::path::PathBuf::from("saves/codemason-1.json")],
            selected: 0,
            scroll_offset: 0,
            config_dir: std::path::PathBuf::from("target/temp/task33b-config"),
        });
    });
    harness.run();
    assert!(dialog_shown(&harness, CONFIG_SAVES_TITLE));
    assert!(harness.query_by_label("codemason-1.json").is_some());

    type_key(&mut harness, egui::Key::Escape, None);
    let app = harness.state().app();
    assert!(app.config_save_picker.is_none());
    assert_eq!(app.status, status_text::CONFIG_LIST_CANCELLED);
}

#[test]
fn test_run_cost_banner_is_a_material_snackbar_with_a_dismiss_action() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.session.run_cost_banner = Some("* run complete * 10+20 tokens *".to_string());
        app.session.run_cost_banner_at = Some(std::time::Instant::now());
    });
    harness.run();
    // The banner keeps `BANNER_LABEL` as its accessible name (a
    // `Role::Status`, the summary read under it) and Dismiss as its one
    // action, which is what a Material snackbar is.
    harness.get_by_role_and_label(Role::Status, BANNER_LABEL);
    harness.get_by_role_and_label(Role::Button, DISMISS_BANNER);
    assert!(
        harness
            .query_by_label_contains("* run complete * 10+20 tokens *")
            .is_some(),
        "the summary is the snackbar's message"
    );
    assert!(
        harness
            .query_by_role_and_label(Role::MenuItem, DISMISS_BANNER)
            .is_none(),
        "the action is a button, not a menu row"
    );
}

/// The banner starts below the pane tab row, so it does not cover the tabs.
#[test]
fn test_run_cost_banner_sits_below_the_pane_tab_row() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.session.run_cost_banner = Some("* run complete * 10+20 tokens *".to_string());
        app.session.run_cost_banner_at = Some(std::time::Instant::now());
    });
    harness.run();
    let tab = harness.get_by_role_and_label(Role::Tab, LOG_LABEL).rect();
    let banner = harness
        .get_by_role_and_label(Role::Status, BANNER_LABEL)
        .rect();
    assert!(
        banner.top() >= tab.bottom(),
        "the banner {banner:?} covers the tab row, which ends at {}",
        tab.bottom()
    );
}

#[test]
fn test_run_cost_banner_dismiss_and_typing() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.session.run_cost_banner = Some("* run complete * 10+20 tokens *".to_string());
        app.session.run_cost_banner_at = Some(std::time::Instant::now());
    });
    harness.run();
    assert!(harness.query_by_label(BANNER_LABEL).is_some());
    harness.get_by_label(DISMISS_BANNER).click();
    harness.run();
    assert!(harness.state().app().session.run_cost_banner.is_none());

    // As in the TUI, a typed character dismisses the banner and still types.
    harness.state_mut().app_mut().session.run_cost_banner = Some("again".to_string());
    harness.run();
    type_key(&mut harness, egui::Key::A, Some("a"));
    let app = harness.state().app();
    assert!(app.session.run_cost_banner.is_none());
    assert_eq!(app.session.input, "a");

    // A non-character key is used up dismissing it, as in the TUI.
    harness.state_mut().app_mut().session.run_cost_banner = Some("again".to_string());
    harness.run();
    type_key(&mut harness, egui::Key::Backspace, None);
    let app = harness.state().app();
    assert!(app.session.run_cost_banner.is_none());
    assert_eq!(app.session.input, "a");
}

/// Gives the App the summary of a run that has just finished.
fn finish_run(app: &mut App) {
    app.session.run_cost_banner = Some("* run complete * 10+20 tokens *".to_string());
    app.session.run_cost_banner_at = Some(std::time::Instant::now());
}

/// Where the notice called `label` is.
fn notice_rect(harness: &Harness<'_, Shell>, label: &str) -> egui::Rect {
    harness.get_by_role_and_label(Role::Status, label).rect()
}

/// Asserts that the banner is below `edge`, in the upper half of the window and clear
/// of the prompt. Returns its rectangle.
fn assert_banner_below(harness: &Harness<'_, Shell>, edge: f32) -> egui::Rect {
    let banner = notice_rect(harness, BANNER_LABEL);
    let window = harness.ctx.content_rect();
    assert!(banner.top() >= edge, "{banner} is above {edge}");
    assert!(banner.bottom() < window.center().y, "{banner} in {window}");
    let prompt = harness.ctx.read_response(prompt_id(&harness.ctx));
    let prompt = prompt.expect("the prompt is drawn").rect;
    assert!(!banner.intersects(prompt), "{banner} over {prompt}");
    banner
}

#[test]
fn banner_is_below_the_ribbon() {
    let (_rt, _events, mut harness) = rig(finish_run);
    harness.run();
    let tabs = harness.get_by_label("Collapse the ribbon").rect();
    let open = assert_banner_below(&harness, tabs.bottom() + BAND_HEIGHT);

    harness.get_by_label("Collapse the ribbon").click();
    harness.run();
    let tabs = harness.get_by_label("Expand the ribbon").rect();
    let collapsed = assert_banner_below(&harness, tabs.bottom());
    assert!(collapsed.top() < open.top(), "{collapsed} follows {open}");
}

#[test]
fn banner_is_below_the_title_strip_of_a_session_window() {
    let frame = craft_window::policy::Frame::Integrated(craft_window::policy::Captions {
        family: craft_window::policy::CaptionFamily::Generic,
        layout: craft_window::Layout {
            left: Vec::new(),
            right: vec![craft_window::Button::Close],
        },
    });
    let mut rig = panel_rig::rig_over(crate::scratch_tempdir("panel-windows-"), frame);
    let [id] = panel_rig::open_sessions(&mut rig, ["a"]);
    let window = viewport_id(rig.tear_off_session(&id));
    rig.act(finish_run);
    rig.steps(3);
    let banner = rig.windows.rect(window, Role::Status, BANNER_LABEL);
    let close = rig.windows.rect(window, Role::Button, CLOSE_LABEL);
    let prompt = rig
        .windows
        .rect(window, Role::MultilineTextInput, PROMPT_LABEL);
    assert!(banner.top() >= close.bottom(), "{banner} over {close}");
    assert!(banner.bottom() < prompt.top() / 2.0, "{banner}, {prompt}");
    // This window has no ribbon, so it does not take the place from the main one.
    let ribbon = TITLE_STRIP_HEIGHT + TAB_HEIGHT + BAND_HEIGHT;
    assert!(banner.top() < ribbon, "{banner}");
}

#[test]
fn banner_and_progress_card_do_not_overlap() {
    let (_rt, _events, mut harness) = rig(|app| {
        finish_run(app);
        app.model_download_state = Some(ModelDownloadState {
            provider_id: "ollama".to_string(),
            model_id: "llama".to_string(),
            percent: 40.0,
            started_at: std::time::Instant::now(),
        });
    });
    // The card asks for a frame every quarter second, so `run` would not end.
    harness.run_steps(4);
    // An open ribbon reaches further down than the card.
    harness.get_by_label("Collapse the ribbon").click();
    harness.run_steps(4);
    let card = harness
        .get_by_role_and_label(Role::ProgressIndicator, DOWNLOAD_LABEL)
        .rect();
    let banner = assert_banner_below(&harness, card.bottom());
    assert!(!banner.intersects(card), "{banner} over {card}");

    // Once the download ends, the banner moves up to the ribbon.
    harness.state_mut().app_mut().model_download_state = None;
    harness.run_steps(4);
    let alone = notice_rect(&harness, BANNER_LABEL);
    assert!(alone.top() < banner.top(), "{alone} was {banner}");
}

#[test]
fn snackbar_stays_at_the_bottom() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.research_alert = Some(ResearchAlert {
            name: "topic-a".to_string(),
            changed: 2,
            changes_path: None,
            summary: None,
            directory: None,
        });
    });
    harness.run();
    let alert = notice_rect(&harness, ALERT_LABEL);
    let window = harness.ctx.content_rect();
    assert!(alert.top() > window.center().y, "{alert} in {window}");
}

#[test]
fn test_dialog_dispatch_follows_app_core_key_priority_for_the_new_dialogs() {
    // A pending question leaves the window non-modal (FR-015, FR-027): it is
    // not a dialog, so the dialogs below it keep their ordinary priority and
    // the transcript widget is drawn beside them.
    let (_rt, events, mut harness) = rig(|app| {
        app.notice_open = true;
        app.notice_title = " Note ".to_string();
        app.session.pending_forcecleanup = Some(PendingForceCleanup {
            team_name: "alpha".to_string(),
            active_members: Vec::new(),
        });
        app.sidebar.menu = Some(selection_menu());
    });
    ask(&events, "q-7", &["x"]);
    harness.run();
    assert_eq!(active(harness.state().app()), Some(ActiveDialog::Notice));
    assert!(dialog_shown(&harness, "Note"));
    assert!(
        harness.query_by_label(AGENT_WAITING_LABEL).is_some(),
        "the widget is drawn in the transcript beside the notice"
    );

    type_key(&mut harness, egui::Key::Enter, None);
    assert_eq!(
        active(harness.state().app()),
        Some(ActiveDialog::ForceCleanup)
    );
    type_key(&mut harness, egui::Key::Escape, None);
    assert_eq!(
        active(harness.state().app()),
        Some(ActiveDialog::SessionMenu)
    );
    assert!(
        harness.state().app().session.questions.len() == 1,
        "the question is still pending: no key settled it"
    );
}

#[test]
fn test_answering_a_free_text_question_gives_the_keyboard_back_to_the_prompt() {
    // The answer field is a widget control, not a modal: answering it puts the
    // keyboard back where it was, so the next character types into the prompt.
    let (_rt, events, mut harness) = rig(|_| {});
    harness
        .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
        .focus();
    harness.run();
    ask(&events, "q-8", &[]);
    harness.run();
    wait_shown(&mut harness);

    harness.get_by_label(ANSWER_LABEL).focus();
    type_key(&mut harness, egui::Key::K, Some("k"));
    harness.get_by_label(SUBMIT).click();
    harness.run();
    harness.run();

    assert!(
        harness.state().app().session.questions.is_empty(),
        "Submit answered the question"
    );
    // Nothing locked the prompt: it still takes the next character.
    type_key(&mut harness, egui::Key::Y, Some("y"));
    assert_eq!(harness.state().app().session.input, "y");
}

#[test]
fn test_timed_question_behind_another_modal_auto_answers_its_default() {
    // A pending question is not a dialog: a real dialog is drawn over it and
    // still owns the keys (FR-015), and the question's own timer still settles
    // it (FR-019).
    let (_rt, events, mut harness) = rig(|app| app.show_shortcuts = true);
    let mut bus = harness.state().app().event_bus.subscribe();
    events
        .send(Event::QuestionRequested {
            session_id: SESSION.to_string(),
            request_id: "q-9".to_string(),
            question: "Proceed?".to_string(),
            options: vec!["yes".to_string(), "no".to_string()],
            default_index: Some(1),
            secret: false,
        })
        .expect("send question");
    harness.run();
    assert!(
        !dialog_shown(&harness, "Question") && !dialog_shown(&harness, "Agent Question"),
        "the question is not a modal, so no dialog draws it"
    );
    assert_eq!(active(harness.state().app()), Some(ActiveDialog::Shortcuts));
    assert_eq!(
        answers(&mut bus),
        [] as [(std::string::String, std::string::String); 0]
    );

    // The question's 6000 s timeout passes on the test clock; nothing sleeps.
    // The clock is advanced well past the deadline rather than just past it:
    // the frozen instant is anchored to `Instant::now()` when the test starts,
    // and `App::timer_now_ms` measures the freeze as an offset from the real
    // clock read at each sweep, so every second of real time the test spends
    // between freezing and sweeping eats into a bare-second margin. Four
    // timeouts leave three hours of slack, which no test run consumes.
    harness
        .state_mut()
        .app_mut()
        .advance_permission_clock_for_tests(std::time::Duration::from_secs(24_002));
    harness.run();

    assert_eq!(
        answers(&mut bus),
        vec![("q-9".to_string(), "no".to_string())]
    );
    let app = harness.state().app();
    assert!(app.session.questions.is_empty());
    assert!(app.show_shortcuts, "the panel above it is untouched");
}

/// Open the `/loop` dialog with the goal field active; the runtime is
/// returned so it outlives the harness.
fn loop_on_goal() -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let (rt, _events, mut harness) = rig(codemason_app_core::app::open_loop_setup);
    harness.run();
    type_key(&mut harness, egui::Key::Tab, None);
    (rt, harness)
}

/// The loop dialog's goal text.
fn goal(harness: &Harness<'static, Shell>) -> Option<String> {
    harness
        .state()
        .app()
        .loop_setup
        .as_ref()
        .map(|s| s.goal_field.text().to_string())
}

#[test]
fn test_loop_goal_takes_text_with_no_key_once() {
    let (_rt, mut harness) = loop_on_goal();
    harness
        .input_mut()
        .events
        .push(egui::Event::Text("\u{fc}".to_string()));
    harness.run();
    assert_eq!(goal(&harness).as_deref(), Some("\u{fc}"));
}

#[test]
fn test_loop_goal_takes_an_ime_commit_once() {
    let (_rt, mut harness) = loop_on_goal();
    harness
        .input_mut()
        .events
        .push(egui::Event::Ime(egui::ImeEvent::Commit(
            "na\u{ef}ve".to_string(),
        )));
    harness.run();
    assert_eq!(goal(&harness).as_deref(), Some("na\u{ef}ve"));
}

#[test]
fn test_loop_goal_altgr_types_its_character_not_the_key() {
    let (_rt, mut harness) = loop_on_goal();
    let altgr = egui::Modifiers {
        ctrl: true,
        alt: true,
        ..egui::Modifiers::NONE
    };
    let input = harness.input_mut();
    input.events.push(egui::Event::Key {
        key: egui::Key::Q,
        physical_key: Some(egui::Key::Q),
        pressed: true,
        repeat: false,
        modifiers: altgr,
    });
    input.events.push(egui::Event::Text("@".to_string()));
    input.events.push(egui::Event::Key {
        key: egui::Key::Q,
        physical_key: Some(egui::Key::Q),
        pressed: false,
        repeat: false,
        modifiers: altgr,
    });
    harness.run();
    assert_eq!(goal(&harness).as_deref(), Some("@"));
}

#[test]
fn test_loop_goal_takes_a_paste_once() {
    let (_rt, mut harness) = loop_on_goal();
    harness
        .input_mut()
        .events
        .push(egui::Event::Paste("fix\r\nthe build".to_string()));
    harness.run();
    assert_eq!(goal(&harness).as_deref(), Some("fix the build"));
    assert!(
        harness.state().app().loop_setup.is_some(),
        "the line break did not start the loop"
    );
}

#[test]
fn test_loop_paste_is_ignored_off_the_text_fields() {
    let (_rt, _events, mut harness) = rig(|app| {
        codemason_app_core::app::open_loop_setup(app);
        if let Some(state) = app.loop_setup.as_mut() {
            state.active_field = LoopSetupField::Checkpoints;
        }
    });
    harness.run();
    let checkpoints = |harness: &Harness<'static, Shell>| {
        harness
            .state()
            .app()
            .loop_setup
            .as_ref()
            .map(|s| s.checkpoints)
    };
    let before = checkpoints(&harness);
    assert!(before.is_some());

    // A paste holding a space would toggle checkpoints if typed as keys.
    harness
        .input_mut()
        .events
        .push(egui::Event::Paste("a b".to_string()));
    harness.run();
    assert_eq!(
        checkpoints(&harness),
        before,
        "a paste never toggles checkpoints"
    );

    // On the agent picker a paste is ignored too.
    if let Some(state) = harness.state_mut().app_mut().loop_setup.as_mut() {
        state.active_field = LoopSetupField::Agent;
    }
    harness
        .input_mut()
        .events
        .push(egui::Event::Paste("goal text".to_string()));
    harness.run();
    let app = harness.state().app();
    let state = app.loop_setup.as_ref().expect("dialog still open");
    assert_eq!(state.goal_field.text(), "");
    assert_eq!(state.checkpoints, before.unwrap_or_default());
    assert_eq!(app.session.input, "");
}

#[test]
fn test_properties_description_takes_paste_and_text_with_no_key() {
    let (_rt, _events, mut harness) = rig(|app| app.sidebar.properties = Some(properties()));
    harness.run();
    let input = harness.input_mut();
    input.events.push(egui::Event::Paste("caf".to_string()));
    input.events.push(egui::Event::Text("\u{e9}".to_string()));
    harness.run();
    let description = harness
        .state()
        .app()
        .sidebar
        .properties
        .as_ref()
        .map(|p| p.description.text().to_string());
    assert_eq!(description.as_deref(), Some("caf\u{e9}"));
}

#[test]
fn test_db_prune_dialog_keys_work_with_the_prompt_focused() {
    let (_rt, _events, mut harness) = rig(|_| {});
    harness.run();
    harness
        .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
        .focus();
    harness.run();
    // `/db prune` typed in the prompt opens the dialog while the prompt
    // still has the keyboard; a Right pressed in the very next frame (before
    // egui's modal takes the focus) must reach app-core, not the caret.
    harness.state_mut().app_mut().open_db_prune_confirm(30);
    type_key(&mut harness, egui::Key::ArrowRight, None);
    assert!(dialog_shown(&harness, &db_prune_title(30)));
    assert!(harness.state().app().db_prune_confirm_is_yes());
    type_key(&mut harness, egui::Key::Enter, None);
    harness.run();
    let app = harness.state().app();
    assert!(!app.db_prune_confirm_open, "Enter on Yes runs the prune");
    assert_eq!(app.session.input, "");
}

#[test]
fn test_context_menu_rows_are_material_items_with_their_icons_and_state() {
    // Pin an empty clipboard so Paste's enabled state does not follow the host.
    let _clipboard = codemason_app_core::clipboard::ClipboardTestOverrideGuard::new("");
    let (_rt, _events, mut harness) = rig(|app| {
        app.session.input = "hello world".to_string();
        app.session.input_cursor = 11;
        app.open_context_menu(0, 0, SelectionPane::Input, true);
    });
    harness.run();
    assert_eq!(
        active(harness.state().app()),
        Some(ActiveDialog::ContextMenu)
    );

    // The menu is one Material menu surface holding a row per action: the
    // label is the row (its icon is painted) and app-core's enabled state
    // and cursor come through, so the chrome adds nothing app-core did not
    // decide.
    harness.get_by_role_and_label(Role::MenuListPopup, CONTEXT_MENU_LABEL);
    let menu = {
        let app = harness.state().app();
        app.context_menu.clone().expect("menu open")
    };
    assert_eq!(menu.items.len(), 3, "Cut, Copy and Paste on the prompt");
    for (action, enabled) in &menu.items {
        let row = harness.get_by_role_and_label(Role::MenuItem, item_label(*action));
        assert_eq!(
            !row.accesskit_node().is_disabled(),
            *enabled,
            "{} mirrors app-core's enabled state",
            item_label(*action)
        );
    }
    let on_cursor = item_label(menu.items[menu.selected].0);
    assert_eq!(
        harness
            .get_by_role_and_label(Role::MenuItem, on_cursor)
            .accesskit_node()
            .is_selected(),
        Some(true),
        "the row app-core's cursor is on is the selected item"
    );

    // A disabled action is not chosen by a click, as the plain disabled
    // button was not: nothing runs and the prompt keeps its text.
    assert!(!menu.items[2].1, "Paste is disabled with no clipboard");
    harness
        .get_by_role_and_label(Role::MenuItem, item_label(ContextAction::Paste))
        .click();
    harness.run();
    let app = harness.state().app();
    assert_eq!(app.session.input, "hello world", "nothing was pasted");
}

/// An open `New session` dialog for project `demo`, with the proposal the
/// dialog opens with.
fn new_session(app: &mut App) -> codemason_app_core::new_session_dialog::NewSessionDialog {
    let dialog = codemason_app_core::new_session_dialog::NewSessionDialog {
        project_id: "p-1".to_string(),
        project_name: "demo".to_string(),
        branch: None,
        name: codemason_app_core::input_field::InputField::with_text("peaceful_bohr"),
        focus: codemason_app_core::new_session_dialog::Field::Name,
        error: None,
    };
    app.sidebar.new_session = Some(dialog.clone());
    dialog
}

#[test]
fn test_new_session_dialog_typing_paste_and_esc() {
    let (_rt, _events, mut harness) = rig(|app| {
        new_session(app);
    });
    harness.run();
    let title = "New session: demo";
    assert!(dialog_shown(&harness, title), "the dialog is drawn");
    assert_eq!(
        harness.get_by_label(NAME_LABEL).value().as_deref(),
        Some("peaceful_bohr"),
        "the field shows the proposed name"
    );

    type_key(&mut harness, egui::Key::X, Some("x"));
    harness
        .input_mut()
        .events
        .push(egui::Event::Paste("yz".to_string()));
    harness.run();
    let name = harness
        .state()
        .app()
        .sidebar
        .new_session
        .as_ref()
        .map(|d| d.name.text().to_string());
    assert!(
        name.as_deref().is_some_and(|n| n.ends_with("xyz")),
        "typing and pasting reach the name field: {name:?}"
    );
    assert_eq!(harness.state().app().session.input, "", "not the prompt");

    type_key(&mut harness, egui::Key::Escape, None);
    assert!(harness.state().app().sidebar.new_session.is_none());
}

#[test]
fn test_new_session_dialog_on_a_branch_draws_both_fields_and_tab_switches() {
    let (_rt, _events, mut harness) = rig(|app| {
        let dialog = codemason_app_core::new_session_dialog::NewSessionDialog {
            project_id: "p-1".to_string(),
            project_name: "demo".to_string(),
            branch: Some(codemason_app_core::input_field::InputField::with_text(
                "focused_turing",
            )),
            name: codemason_app_core::input_field::InputField::with_text("peaceful_bohr"),
            focus: codemason_app_core::new_session_dialog::Field::Name,
            error: None,
        };
        app.sidebar.new_session = Some(dialog);
    });
    harness.run();
    assert!(dialog_shown(
        &harness,
        "New session on branch focused_turing: demo"
    ));
    assert_eq!(
        harness.get_by_label(NAME_LABEL).value().as_deref(),
        Some("peaceful_bohr"),
        "the name field shows the session's name"
    );
    assert_eq!(
        harness.get_by_label(BRANCH_LABEL).value().as_deref(),
        Some("focused_turing"),
        "the branch field shows the branch"
    );

    // Typing goes to the name only until Tab moves the keyboard.
    type_key(&mut harness, egui::Key::X, Some("x"));
    let dialog = harness
        .state()
        .app()
        .sidebar
        .new_session
        .clone()
        .expect("still open");
    assert_eq!(dialog.name.text(), "peaceful_bohrx");
    assert_eq!(
        dialog
            .branch
            .as_ref()
            .map(|b| b.text().to_string())
            .as_deref(),
        Some("focused_turing"),
        "the branch is untouched"
    );

    type_key(&mut harness, egui::Key::Tab, None);
    type_key(&mut harness, egui::Key::Y, Some("y"));
    let dialog = harness
        .state()
        .app()
        .sidebar
        .new_session
        .clone()
        .expect("still open");
    assert_eq!(
        dialog.focus,
        codemason_app_core::new_session_dialog::Field::Branch,
        "Tab moves to the branch field"
    );
    assert_eq!(
        dialog.branch.as_ref().map(|b| b.text().to_string()),
        Some("focused_turingy".to_string()),
        "the branch takes the typing"
    );
    assert_eq!(
        dialog.name.text(),
        "peaceful_bohrx",
        "the name is unchanged"
    );
    assert_eq!(harness.state().app().session.input, "", "not the prompt");
}

#[test]
fn test_new_session_dialog_tab_then_paste_in_one_frame_pastes_into_the_branch() {
    let (_rt, _events, mut harness) = rig(|app| {
        let dialog = codemason_app_core::new_session_dialog::NewSessionDialog {
            project_id: "p-1".to_string(),
            project_name: "demo".to_string(),
            branch: Some(codemason_app_core::input_field::InputField::with_text(
                "focused_turing",
            )),
            name: codemason_app_core::input_field::InputField::with_text("peaceful_bohr"),
            focus: codemason_app_core::new_session_dialog::Field::Name,
            error: None,
        };
        app.sidebar.new_session = Some(dialog);
    });
    harness.run();

    // Tab and the paste arrive in the same frame, as a fast Tab then Ctrl+V
    // does. The paste belongs to the field the Tab selected.
    let input = harness.input_mut();
    input.events.push(key_event(egui::Key::Tab, true));
    input.events.push(egui::Event::Paste("/fix".to_string()));
    input.events.push(key_event(egui::Key::Tab, false));
    harness.run();

    let dialog = harness
        .state()
        .app()
        .sidebar
        .new_session
        .clone()
        .expect("still open");
    assert_eq!(
        dialog.focus,
        codemason_app_core::new_session_dialog::Field::Branch,
        "the Tab moved the keyboard to the branch"
    );
    assert_eq!(
        dialog.branch.as_ref().map(|b| b.text().to_string()),
        Some("focused_turing/fix".to_string()),
        "the paste went into the branch the Tab selected"
    );
    assert_eq!(
        dialog.name.text(),
        "peaceful_bohr",
        "the name the Tab left is untouched"
    );
    assert_eq!(harness.state().app().session.input, "", "not the prompt");
}

/// A click on a field and the typing after it in one frame: the text lands in
/// the field the pointer chose, at the caret the pointer chose.
///
/// The frame's keys are routed before the frame is drawn, so a caret moved from
/// a field's own response would arrive *after* the typing beside it and be
/// undone. `dialogs::prepare` therefore resolves the press against the box the
/// user clicked, before the router runs - which is what this asserts.
#[test]
fn test_new_session_dialog_click_then_type_in_one_frame_types_where_clicked() {
    let (_rt, _events, mut harness) = rig(|app| {
        let dialog = codemason_app_core::new_session_dialog::NewSessionDialog {
            project_id: "p-1".to_string(),
            project_name: "demo".to_string(),
            branch: Some(codemason_app_core::input_field::InputField::with_text(
                "focused_turing",
            )),
            name: codemason_app_core::input_field::InputField::with_text("peaceful_bohr"),
            focus: codemason_app_core::new_session_dialog::Field::Name,
            error: None,
        };
        app.sidebar.new_session = Some(dialog);
    });
    harness.run();
    let name = harness.get_by_label(NAME_LABEL).rect();
    let branch = harness.get_by_label(BRANCH_LABEL).rect();

    // A press on the branch field, and a character typed after it, in one
    // frame. Typing goes to the field with the keyboard, so the press has to
    // have taken it already - and to the caret the press picked.
    let input = harness.input_mut();
    input.events.push(egui::Event::PointerButton {
        pos: over_text(branch, 20.0),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    input.events.push(egui::Event::Text("z".to_string()));
    harness.step();

    let dialog = harness
        .state()
        .app()
        .sidebar
        .new_session
        .clone()
        .expect("still open");
    assert_eq!(
        dialog.focus,
        codemason_app_core::new_session_dialog::Field::Branch,
        "the press took the keyboard in its own frame, before the typing"
    );
    assert_eq!(
        dialog.name.text(),
        "peaceful_bohr",
        "the name the press left is untouched"
    );
    let branch_text = dialog
        .branch
        .as_ref()
        .map(|b| b.text().to_string())
        .expect("the branch is drawn");
    assert!(
        branch_text.contains('z'),
        "the character landed in the branch the press chose: {branch_text}"
    );
    assert_ne!(
        branch_text, "focused_turingz",
        "the character landed at the caret the press picked, not at the end"
    );
    assert_eq!(
        branch_text.chars().count(),
        "focused_turing".chars().count() + 1,
        "exactly one character was inserted, so the click moved the caret rather \
         than replacing anything: {branch_text}"
    );
    assert_eq!(harness.state().app().session.input, "", "not the prompt");
    // The name field's box is untouched by all this.
    assert_eq!(harness.get_by_label(NAME_LABEL).rect(), name);
}

/// A paste, then a `Tab`, in one frame: the paste belongs to the field that
/// had the keyboard when it was typed, and the `Tab` still moves on afterwards.
#[test]
fn test_new_session_dialog_paste_then_tab_in_one_frame_pastes_into_the_name() {
    let (_rt, _events, mut harness) = rig(|app| {
        let dialog = codemason_app_core::new_session_dialog::NewSessionDialog {
            project_id: "p-1".to_string(),
            project_name: "demo".to_string(),
            branch: Some(codemason_app_core::input_field::InputField::with_text(
                "focused_turing",
            )),
            name: codemason_app_core::input_field::InputField::with_text("peaceful_bohr"),
            focus: codemason_app_core::new_session_dialog::Field::Name,
            error: None,
        };
        app.sidebar.new_session = Some(dialog);
    });
    harness.run();

    let input = harness.input_mut();
    input.events.push(egui::Event::Paste("/fix".to_string()));
    input.events.push(key_event(egui::Key::Tab, true));
    input.events.push(key_event(egui::Key::Tab, false));
    harness.run();

    let dialog = harness
        .state()
        .app()
        .sidebar
        .new_session
        .clone()
        .expect("still open");
    assert_eq!(
        dialog.name.text(),
        "peaceful_bohr/fix",
        "the paste went into the field that had the keyboard"
    );
    assert_eq!(
        dialog.branch.as_ref().map(|b| b.text().to_string()),
        Some("focused_turing".to_string()),
        "the branch is untouched"
    );
    assert_eq!(
        dialog.focus,
        codemason_app_core::new_session_dialog::Field::Branch,
        "the Tab still moved the keyboard"
    );
}

/// A typed character, then a `Tab`, in one frame: the character belongs to the
/// field that had the keyboard when it was typed, and the `Tab` still moves on
/// afterwards. The paste handling must not reorder these.
#[test]
fn test_new_session_dialog_typed_then_tab_in_one_frame_types_into_the_name() {
    let (_rt, _events, mut harness) = rig(|app| {
        let dialog = codemason_app_core::new_session_dialog::NewSessionDialog {
            project_id: "p-1".to_string(),
            project_name: "demo".to_string(),
            branch: Some(codemason_app_core::input_field::InputField::with_text(
                "focused_turing",
            )),
            name: codemason_app_core::input_field::InputField::with_text("peaceful_bohr"),
            focus: codemason_app_core::new_session_dialog::Field::Name,
            error: None,
        };
        app.sidebar.new_session = Some(dialog);
    });
    harness.run();

    let input = harness.input_mut();
    input.events.push(key_event(egui::Key::X, true));
    input.events.push(egui::Event::Text("x".to_string()));
    input.events.push(key_event(egui::Key::X, false));
    input.events.push(key_event(egui::Key::Tab, true));
    input.events.push(key_event(egui::Key::Tab, false));
    harness.run();

    let dialog = harness
        .state()
        .app()
        .sidebar
        .new_session
        .clone()
        .expect("still open");
    assert_eq!(
        dialog.name.text(),
        "peaceful_bohrx",
        "the typed character went into the field that had the keyboard"
    );
    assert_eq!(
        dialog.branch.as_ref().map(|b| b.text().to_string()),
        Some("focused_turing".to_string()),
        "the branch the Tab selected took none of the typing"
    );
    assert_eq!(
        dialog.focus,
        codemason_app_core::new_session_dialog::Field::Branch,
        "the Tab still moved the keyboard"
    );
}

/// Two pastes with a `Tab` between them, all in one frame: each paste belongs
/// to the field that had the keyboard at its own place in the frame, which is
/// only true when navigation and pastes are applied in the order they arrived.
/// Draining the pastes ahead of the `Tab` puts both in the name.
#[test]
fn test_new_session_dialog_paste_tab_paste_in_one_frame_splits_across_the_fields() {
    let (_rt, _events, mut harness) = rig(|app| {
        let dialog = codemason_app_core::new_session_dialog::NewSessionDialog {
            project_id: "p-1".to_string(),
            project_name: "demo".to_string(),
            branch: Some(codemason_app_core::input_field::InputField::with_text(
                "focused_turing",
            )),
            name: codemason_app_core::input_field::InputField::with_text("peaceful_bohr"),
            focus: codemason_app_core::new_session_dialog::Field::Name,
            error: None,
        };
        app.sidebar.new_session = Some(dialog);
    });
    harness.run();

    let input = harness.input_mut();
    input.events.push(egui::Event::Paste("-one".to_string()));
    input.events.push(key_event(egui::Key::Tab, true));
    input.events.push(egui::Event::Paste("-two".to_string()));
    input.events.push(key_event(egui::Key::Tab, false));
    harness.run();

    let dialog = harness
        .state()
        .app()
        .sidebar
        .new_session
        .clone()
        .expect("still open");
    assert_eq!(
        dialog.name.text(),
        "peaceful_bohr-one",
        "the paste before the Tab went into the name that had the keyboard"
    );
    assert_eq!(
        dialog.branch.as_ref().map(|b| b.text().to_string()),
        Some("focused_turing-two".to_string()),
        "the paste after the Tab went into the branch the Tab selected"
    );
    assert_eq!(
        dialog.focus,
        codemason_app_core::new_session_dialog::Field::Branch,
        "the Tab still moved the keyboard"
    );
    assert_eq!(harness.state().app().session.input, "", "not the prompt");
}

#[test]
fn test_new_session_dialog_draws_its_buttons_and_refusal() {
    let (_rt, _events, mut harness) = rig(|app| {
        let mut dialog = new_session(app);
        dialog.error = Some("`/work` is outside every permitted root".to_string());
        app.sidebar.new_session = Some(dialog);
    });
    harness.run();
    assert!(dialog_shown(&harness, "New session: demo"));
    harness.get_by_label(CREATE);
    harness.get_by_label(CANCEL_NEW_SESSION);
    assert!(
        harness
            .query_by_label_contains("outside every permitted root")
            .is_some(),
        "the refusal is shown inside the dialog"
    );
    // The dialog is the App's modal, so the prompt gives up its typing.
    assert_eq!(
        active(harness.state().app()),
        Some(ActiveDialog::NewSession)
    );
    assert!(codemason_gui::dialogs::locks_prompt(harness.state().app()));
}

#[test]
fn test_rename_dialog_edits_the_title_and_saves_with_enter() {
    let (_rt, _events, mut harness) = rig(|app| {
        let mut name = codemason_app_core::input_field::InputField::with_text("Old title");
        name.select_all();
        app.sidebar.rename = Some(codemason_app_core::rename_dialog::RenameDialog {
            session_id: SESSION.to_string(),
            current: "Old title".to_string(),
            name,
            error: None,
        });
    });
    harness.run();
    assert!(
        dialog_shown(&harness, rename_title()),
        "the dialog is drawn"
    );
    assert_eq!(
        harness.get_by_label(RENAME_NAME_LABEL).value().as_deref(),
        Some("Old title"),
        "the field shows the current title"
    );
    assert!(
        harness
            .query_by_label_contains("Currently: Old title")
            .is_some(),
        "the field says what the title is now"
    );

    // The title is selected, so typing one character replaces all of it.
    type_key(&mut harness, egui::Key::X, Some("x"));
    let typed = harness
        .state()
        .app()
        .sidebar
        .rename
        .as_ref()
        .map(|d| d.name.text().to_string());
    assert_eq!(typed.as_deref(), Some("x"), "typing replaced the title");
    assert_eq!(harness.state().app().session.input, "", "not the prompt");

    type_key(&mut harness, egui::Key::Escape, None);
    assert!(harness.state().app().sidebar.rename.is_none());
}

/// Typing and then Enter in one frame saves what was typed, not the value the
/// dialog held before the edit: the edit is applied by the field during the draw,
/// which runs after the key router, so the confirm is held back to the frame that
/// follows it.
#[test]
fn test_rename_dialog_typed_then_enter_in_one_frame_saves_the_typed_title() {
    let (_rt, _events, mut harness) = rig(|app| {
        // The rename saves into storage, so the session it renames has to exist.
        app.storage
            .create_session(SESSION, "/tmp/demos")
            .expect("the session is created");
        let mut name = codemason_app_core::input_field::InputField::with_text("Old title");
        name.select_all();
        app.sidebar.rename = Some(codemason_app_core::rename_dialog::RenameDialog {
            session_id: SESSION.to_string(),
            current: "Old title".to_string(),
            name,
            error: None,
        });
    });
    harness.run();
    assert!(dialog_shown(&harness, rename_title()));

    // The title is selected, so the character replaces all of it, and the Enter
    // arrives before the field has applied that replacement.
    let input = harness.input_mut();
    input.events.push(key_event(egui::Key::X, true));
    input.events.push(egui::Event::Text("x".to_string()));
    input.events.push(key_event(egui::Key::X, false));
    input.events.push(key_event(egui::Key::Enter, true));
    input.events.push(key_event(egui::Key::Enter, false));
    harness.run();
    // The edit lands on this frame; the confirm lands on the next.
    harness.run();

    assert!(
        harness.state().app().sidebar.rename.is_none(),
        "the Enter still saved and closed the dialog"
    );
    let saved = harness
        .state()
        .app()
        .storage
        .list_sessions()
        .expect("the session list reads")
        .into_iter()
        .find(|row| row.id == SESSION)
        .map(|row| row.title);
    assert_eq!(
        saved.as_deref(),
        Some("x"),
        "the saved title is the one that was typed, not the one before it"
    );
}

#[test]
fn test_rename_dialog_draws_its_buttons_and_refusal() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.sidebar.rename = Some(codemason_app_core::rename_dialog::RenameDialog {
            session_id: SESSION.to_string(),
            current: String::new(),
            name: codemason_app_core::input_field::InputField::new(),
            error: Some("the title cannot be blank".to_string()),
        });
    });
    harness.run();
    assert!(dialog_shown(&harness, rename_title()));
    harness.get_by_label(RENAME_SAVE);
    harness.get_by_label(RENAME_CANCEL);
    assert!(
        harness
            .query_by_label_contains("This session is untitled")
            .is_some(),
        "an untitled session says so"
    );
    assert!(
        harness
            .query_by_label_contains("the title cannot be blank")
            .is_some(),
        "the refusal is shown inside the dialog"
    );
    // The dialog is the App's modal, so the prompt gives up its typing.
    assert_eq!(active(harness.state().app()), Some(ActiveDialog::Rename));
    assert!(codemason_gui::dialogs::locks_prompt(harness.state().app()));
}

/// A click on the `Rename session` field puts the caret on the character it
/// hit, and drops the selection the dialog opened with, so typing lands at the
/// click instead of replacing the whole title.
///
/// Before the field took clicks, only the arrow keys and Home/End could move
/// the caret: a click on a name in any of these dialogs did nothing.
#[test]
fn test_rename_dialog_click_puts_the_caret_on_the_clicked_character() {
    let (_rt, _events, mut harness) = rig(|app| {
        let mut name = codemason_app_core::input_field::InputField::with_text("Old title");
        name.select_all();
        app.sidebar.rename = Some(codemason_app_core::rename_dialog::RenameDialog {
            session_id: SESSION.to_string(),
            current: "Old title".to_string(),
            name,
            error: None,
        });
    });
    harness.run();
    let field = harness.get_by_label(RENAME_NAME_LABEL).rect();
    click_at(&mut harness, over_text(field, 20.0));
    let dialog = harness
        .state()
        .app()
        .sidebar
        .rename
        .clone()
        .expect("still open");
    assert_eq!(
        dialog.name.selection_range(),
        None,
        "the click drops the selection the dialog opened with"
    );
    let caret = dialog.name.cursor();
    assert!(
        caret > 0 && caret < "Old title".chars().count(),
        "the caret moved into the title, not to an end: {caret}"
    );

    // Typing lands where the click put the caret, so the title survives.
    type_key(&mut harness, egui::Key::X, Some("x"));
    let typed = harness
        .state()
        .app()
        .sidebar
        .rename
        .as_ref()
        .map(|d| d.name.text().to_string());
    assert!(
        typed
            .as_deref()
            .is_some_and(|t| t.len() == "Old title".len() + 1),
        "typing inserted a character instead of replacing the title: {typed:?}"
    );
}

/// A click on the description in the project `Properties` dialog moves the
/// keyboard and its caret there; the two choice fields hold no caret, so a
/// click on one changes nothing.
#[test]
fn test_properties_dialog_click_puts_the_caret_on_the_clicked_character() {
    let (_rt, _events, mut harness) = rig(|app| {
        let mut dialog = properties();
        dialog.description.set_text("a description", 0);
        // The dialog opens on a choice field, so the click has to move the
        // keyboard as well as the caret.
        dialog.focus = Field::Backend;
        app.sidebar.properties = Some(dialog);
    });
    harness.run();
    let description = harness.get_by_label(DESCRIPTION_LABEL).rect();
    click_at(&mut harness, over_text(description, 20.0));
    let dialog = harness
        .state()
        .app()
        .sidebar
        .properties
        .clone()
        .expect("still open");
    assert_eq!(
        dialog.focus,
        Field::Description,
        "the click gives the description the keyboard"
    );
    assert!(
        dialog.description.cursor() > 0
            && dialog.description.cursor() < "a description".chars().count(),
        "the caret moved into the description: {}",
        dialog.description.cursor()
    );

    // A choice field is not typed into: a click on it leaves the caret alone.
    let before = dialog.description.cursor();
    let backend = harness.get_by_label(BACKEND_LABEL).rect();
    click_at(&mut harness, inside_rect(backend));
    let dialog = harness
        .state()
        .app()
        .sidebar
        .properties
        .as_ref()
        .expect("still open");
    assert_eq!(
        (dialog.focus, dialog.description.cursor()),
        (Field::Description, before),
        "a click on a choice field changes nothing"
    );
}

/// A click on a `/loop` setup text field moves the keyboard to it and its
/// caret to the character it hit, as the arrow keys do.
#[test]
fn test_loop_dialog_click_puts_the_caret_on_the_clicked_character() {
    let (_rt, _events, mut harness) = rig(|app| {
        codemason_app_core::app::open_loop_setup(app);
        if let Some(state) = app.loop_setup.as_mut() {
            state.goal_field =
                codemason_app_core::input_field::InputField::with_text("a long goal");
            state.active_field = LoopSetupField::Agent;
        }
    });
    harness.run();
    let goal = harness.get_by_label("goal").rect();
    click_at(&mut harness, over_text(goal, 20.0));
    let state = harness
        .state()
        .app()
        .loop_setup
        .as_ref()
        .expect("the dialog stays open");
    assert_eq!(
        state.active_field,
        LoopSetupField::Goal,
        "the click gives the field the keyboard"
    );
    let caret = state.goal_field.cursor();
    assert!(
        caret > 0 && caret < "a long goal".chars().count(),
        "the caret moved into the goal: {caret}"
    );
}

/// A click on the provider setup's API key field moves the keyboard and the
/// caret there, and the masked value still reports a position in the secret.
#[test]
fn test_provider_dialog_click_puts_the_caret_on_the_clicked_character() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.provider_setup = Some(ProviderSetupStep::EnterKey {
            provider_id: "openai".to_string(),
            provider_name: "OpenAI (GPT)".to_string(),
            key_field: codemason_app_core::input_field::InputField::with_text(
                "sk-abcdefghijklmnopqrstuvwxyz",
            ),
            endpoint_field: codemason_app_core::input_field::InputField::with_text("https://x"),
            active_field: 1,
            error: None,
        });
    });
    harness.run();
    let field = harness.get_by_label("API key").rect();
    click_at(&mut harness, over_text(field, 20.0));
    let Some(ProviderSetupStep::EnterKey {
        ref key_field,
        ref endpoint_field,
        active_field,
        ..
    }) = harness.state().app().provider_setup
    else {
        panic!("still entering the key");
    };
    assert_eq!(
        active_field, 0,
        "the click gives the key field the keyboard"
    );
    let caret = key_field.cursor();
    assert!(
        caret > 0 && caret < "sk-abcdefghijklmnopqrstuvwxyz".chars().count(),
        "the masked field reports a position in the secret: {caret}"
    );
    assert_eq!(
        endpoint_field.cursor(),
        "https://x".chars().count(),
        "the other field's caret is untouched"
    );
}

/// The caret a provider field draws sits where the step holds it, not at the
/// end of the value.
///
/// The dialog used to pass `None` for every field's cursor, and the field reads
/// `None` as "the caret sits after all the text": a click inside an API key,
/// endpoint or GitLab field moved the insertion position but left the visible
/// caret at the end on every frame after it, so the field looked ready to
/// append while typing would insert elsewhere. `Field` now carries each value's
/// own `ValueCursor`.
#[test]
fn test_provider_dialog_draws_each_field_caret_where_the_step_holds_it() {
    let caret_left = |cursor: usize| {
        let (_rt, _events, mut harness) = rig(|app| {
            let mut url = codemason_app_core::input_field::InputField::with_text("https://gitlab");
            url.set_cursor(cursor);
            app.provider_setup = Some(ProviderSetupStep::GitLabSetup {
                url,
                token: codemason_app_core::input_field::InputField::with_text("glpat-x"),
                active_field: 0,
                error: None,
            });
        });
        harness.run();
        let field = harness.get_by_label("Instance URL").rect();
        // The caret is a `primary`-filled bar one field's text height tall; the
        // one inside this field's own box is the URL's.
        let caret = harness
            .output()
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect) => Some(rect.rect),
                _ => None,
            })
            .find(|r| {
                r.width() == codemason_gui::material::text_field::CARET_WIDTH
                    && field.contains(r.center())
            })
            .expect("the active URL field draws its caret");
        caret.left()
    };

    let at_start = caret_left(0);
    let at_end = caret_left("https://gitlab".chars().count());
    assert!(
        at_start < at_end,
        "the caret follows the step's position rather than sitting at the end: \
         {at_start} vs {at_end}"
    );

    // A caret one character in is one character's width past the start, and
    // strictly short of the end: the field is drawing the position it is given,
    // not the end of the value.
    let one_in = caret_left(1);
    assert!(
        one_in > at_start && one_in < at_end,
        "a caret one character in sits between the two ends: {one_in} \
         ({at_start}..{at_end})"
    );
}

#[test]
fn test_new_session_and_rename_name_fields_keep_their_own_editor_state() {
    // Deep-refactor audit 2026-12-05, GU-15: both dialogs label their field
    // "Session name", and the label was the editor id, so they shared one
    // editor state - Ctrl+Z in one could restore text typed in the other.
    let (_rt, _events, mut harness) = rig(|app| {
        new_session(app);
    });
    harness.run();
    type_key(&mut harness, egui::Key::X, Some("x"));
    harness.run();
    assert!(
        egui::TextEdit::load_state(
            &harness.ctx,
            codemason_gui::dialogs::new_session::name_field_id()
        )
        .is_some(),
        "the New session field keeps its editor state"
    );
    assert!(
        egui::TextEdit::load_state(
            &harness.ctx,
            codemason_gui::dialogs::rename::name_field_id()
        )
        .is_none(),
        "the Rename field shares none of it"
    );
}
