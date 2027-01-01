//! The questions and dialogs of the sessions in windows of their own: each opens in
//! the window that it belongs to, and is answered there.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;

use std::time::{Duration, Instant};

use codemason_app_core::app::cleanup::CleanupReport;
use codemason_app_core::app::research_review::PendingReview;
use codemason_app_core::app::research_review_edit::{Property, RecipePlan, ResearchKind};
use codemason_app_core::app::{
    App, ConfiguredProvider, HOUSEKEEPING_INTERVAL, MessageOrigin, ModelLoadingState,
    ModelPickerEntry, PERMISSION_ANSWER_DELAY, PendingForceCleanup, PendingQuestion,
    PlanApprovalState, PluginStoreBrowser, ProviderSetupStep, ProviderSource, QuestionRequest,
    QueuedInput, RollbackOfferState,
};
use codemason_app_core::research_progress::ResearchProgress;
use codemason_app_core::sessions_sidebar_state;
use codemason_config::permission::PermissionRequest;
use codemason_connectors::CatalogueBrowser;
use codemason_gui::dialogs::about::{self, ABOUT_TITLE};
use codemason_gui::dialogs::confirm::{
    CONFIRM, FORCE_CLEANUP_TITLE, NOTICE_OK, QUIT_CONFIRM_TITLE, ROLLBACK_TITLE,
};
use codemason_gui::dialogs::model_picker::{FILTER_LABEL, MODEL_PICKER_TITLE};
use codemason_gui::dialogs::palette::PALETTE_TITLE;
use codemason_gui::dialogs::permission::{ALLOW, PERMISSION_TITLE};
use codemason_gui::dialogs::progress::LOADING_LABEL;
use codemason_gui::dialogs::research_review::{
    ADD_DETAIL, CONTINUE_RUN, HIDE, NEW_DETAIL, TRACK_TITLE,
};
use codemason_gui::dialogs::research_view::{FIND_LABEL, RESEARCH_VIEW_TITLE};
use codemason_gui::dialogs::scheduled;
use codemason_gui::dialogs::shortcuts::SHORTCUTS_TITLE;
use codemason_gui::dialogs::swarm::{self, SWARM_TITLE};
use codemason_gui::dialogs::{ActiveDialog, active, app_dialog, session_question};
use codemason_gui::dialogs::{cleanup, cleanup_progress};
use codemason_gui::dock::PaneId;
use codemason_gui::panel_windows::{WAITING, WindowKey, viewport_id};
use codemason_gui::panels::plan_widget::REJECT;
use codemason_gui::panels::question_widget::{DISMISS, SELECT_OPTION};
use codemason_gui::panels::research_widget::REVIEW_LIST_LABEL;
use codemason_plugins::StoreKind;
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, ViewportCommand, ViewportId};
use egui_kittest::kittest::Queryable;
use rig::{CTRL, Rig, draft, open_sessions, press, rig, select, selected, view};

/// What a window sends to call for a person when it does not get the focus.
const ATTENTION: ViewportCommand =
    ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational);

/// The sessions `a`, `b` and `c`, the last one selected, with windows for `a` and
/// `b`. The clock of the answer delays stands still.
fn rig_with_windows() -> (Rig, [String; 3], [WindowKey; 2]) {
    let mut rig = rig();
    let ids = open_sessions(&mut rig, ["a", "b", "c"]);
    let windows = [&ids[0], &ids[1]].map(|id| rig.tear_off_session(id));
    rig.app_mut()
        .advance_permission_clock_for_tests(Duration::ZERO);
    rig.steps(3);
    rig.windows.commands(ViewportId::ROOT);
    (rig, ids, windows)
}

/// Lets the window `focused` have the focus of the desktop, or none for the main one.
fn focus(rig: &mut Rig, windows: &[WindowKey; 2], focused: Option<&WindowKey>) {
    for window in windows {
        let id = viewport_id(window);
        rig.windows.set_focused(id, focused == Some(window));
    }
    rig.steps(5);
    for id in [
        ViewportId::ROOT,
        viewport_id(&windows[0]),
        viewport_id(&windows[1]),
    ] {
        rig.windows.commands(id);
    }
}

/// Types `command` in `window` and sends it.
fn send(rig: &mut Rig, window: &WindowKey, command: &str) {
    rig.type_in(window, command);
    rig.press_in(window, Modifiers::NONE, Key::Enter);
}

/// Changes the open session `id`, selected or not.
fn change(rig: &mut Rig, id: &str, act: impl FnOnce(&mut codemason_app_core::app::SessionView)) {
    rig.act(|app| {
        if app.session.session_id.as_deref() == Some(id) {
            act(&mut app.session);
        } else {
            let index = app.background.position(id).expect("it is open");
            act(app.background.view_mut_for_test(index));
        }
    });
}

/// Lets the session `id` ask for a permission.
fn ask(rig: &mut Rig, id: &str, request: &str) {
    let request = PermissionRequest {
        id: request.to_string(),
        session_id: id.to_string(),
        permission: "bash".to_string(),
        patterns: vec!["ls".to_string()],
        metadata: serde_json::Value::Null,
        tool_call_id: None,
    };
    change(rig, id, |view| view.permission_queue.push_back(request));
    rig.steps(3);
}

/// Lets the answer delay pass.
fn wait(rig: &mut Rig) {
    rig.app_mut()
        .advance_permission_clock_for_tests(PERMISSION_ANSWER_DELAY);
    rig.steps(2);
}

/// How many permission requests wait in the session `id`.
fn waiting(rig: &Rig, id: &str) -> usize {
    view(rig, id, |view| view.permission_queue.len())
}

/// Puts `command` in the queue of the session `id`, which goes on at once.
fn queue(rig: &mut Rig, id: &str, command: &str) {
    let entry = QueuedInput {
        text: command.to_string(),
        image_paths: Vec::new(),
        origin: MessageOrigin::User,
    };
    change(rig, id, |view| {
        view.input_queue.push_back(entry);
        view.queue_awaits_focus = true;
    });
    look_at_queues(rig);
}

/// Draws some frames, and the first one looks at the queues.
fn look_at_queues(rig: &mut Rig) {
    let due = Instant::now().checked_sub(HOUSEKEEPING_INTERVAL);
    rig.app_mut().jobs_last_poll = due.expect("the clock is past the interval");
    rig.steps(5);
}

fn rollback(id: &str) -> RollbackOfferState {
    RollbackOfferState {
        session_id: id.to_string(),
        status: "done".to_string(),
        iterations: 1,
        diffstat: String::new(),
        files: Vec::new(),
        ..RollbackOfferState::default()
    }
}

fn model(id: &str) -> ModelPickerEntry {
    ModelPickerEntry {
        provider_id: "test".to_string(),
        id: id.to_string(),
        name: id.to_string(),
        context_window: 128_000,
        max_output: None,
        cost_input: 1.0,
        cost_output: 2.0,
        reasoning: false,
        vision: false,
        tool_use: true,
        thinking_levels: Vec::new(),
        thinking_config: None,
        cost_tier: "Low".to_string(),
        cost_multiplier: "1x".to_string(),
        max_context_window: None,
    }
}

/// Asks for the model picker in `window`. No provider has the name, so nothing
/// leaves the machine, and the list arrives here.
fn open_model_picker(rig: &mut Rig, window: &WindowKey) {
    rig.act(|app| {
        app.configured_provider = Some(ConfiguredProvider {
            id: "test".to_string(),
            name: "test".to_string(),
            source: ProviderSource::Database,
        });
    });
    send(rig, window, "/model");
    let is_loading = |app: &App| {
        matches!(
            app.provider_setup,
            Some(ProviderSetupStep::LoadingModels { .. })
        )
    };
    assert!(is_loading(&rig.app()));
    rig.act(|app| {
        app.provider_setup = Some(ProviderSetupStep::SelectModel {
            provider_id: "test".to_string(),
            provider_name: "test".to_string(),
            models: vec![model("one"), model("two")],
            selected: 0,
        });
    });
    rig.steps(3);
}

/// Whether the main window shows a node with this label.
fn main_has(rig: &Rig, label: &str) -> bool {
    rig.harness.query_all_by_label(label).next().is_some()
}

/// Where the dialog with this title is: in the main window, in that of `a`, of `b`.
fn places(rig: &Rig, windows: &[WindowKey; 2], title: &str) -> [bool; 3] {
    let [a, b] = [&windows[0], &windows[1]].map(|it| rig.windows.has_label(viewport_id(it), title));
    [main_has(rig, title), a, b]
}

/// What the other windows say while a dialog is open in `home`.
fn note(rig: &Rig, home: &WindowKey) -> String {
    let title = rig.windows.title(viewport_id(home));
    format!("Waiting for an answer in \"{title}\"")
}

/// Whether `commands` bring a window to the front.
fn takes_focus(commands: &[ViewportCommand]) -> bool {
    commands.contains(&ViewportCommand::Focus)
}

// ----------------------------------------------------- the questions of a session

#[test]
fn a_permission_blocks_only_its_window() {
    let (mut rig, [a, b, c], windows) = rig_with_windows();
    ask(&mut rig, &a, "one");
    assert_eq!(
        places(&rig, &windows, PERMISSION_TITLE),
        [false, true, false]
    );

    rig.type_in(&windows[1], "in b");
    rig.type_text("in c");
    rig.type_in(&windows[0], "in a");
    let drafts = [&a, &b, &c].map(|id| draft(&rig, id));
    assert_eq!(drafts, ["", "in b", "in c"]);

    wait(&mut rig);
    rig.press_in(&windows[0], Modifiers::NONE, Key::Y);
    assert_eq!(waiting(&rig, &a), 0);
    rig.type_in(&windows[0], "in a");
    assert_eq!(draft(&rig, &a), "in a");
}

#[test]
fn y_in_another_window_answers_nothing() {
    let (mut rig, [a, b, c], windows) = rig_with_windows();
    ask(&mut rig, &a, "one");
    ask(&mut rig, &c, "two");
    wait(&mut rig);
    rig.press_in(&windows[1], Modifiers::NONE, Key::Y);
    assert_eq!([&a, &c].map(|id| waiting(&rig, id)), [1, 1]);
    assert_eq!(draft(&rig, &b), "y");
    // Each window answers its own.
    rig.press_with(Modifiers::NONE, Key::Y);
    assert_eq!([&a, &c].map(|id| waiting(&rig, id)), [1, 0]);
    rig.press_in(&windows[0], Modifiers::NONE, Key::Y);
    assert_eq!([&a, &c].map(|id| waiting(&rig, id)), [0, 0]);
}

/// The main window shows only a note in the place of a session that has a window.
#[test]
fn the_selected_session_is_asked_in_its_window() {
    let (mut rig, [a, ..], windows) = rig_with_windows();
    select(&mut rig, &a);
    for ask_it in [
        |rig: &mut Rig, id: &str| ask(rig, id, "one"),
        |rig: &mut Rig, id: &str| {
            change(rig, id, |view| view.pending_rollback = Some(rollback(id)))
        },
        |rig: &mut Rig, id: &str| {
            change(rig, id, |view| {
                view.pending_forcecleanup = Some(PendingForceCleanup {
                    team_name: "team".to_string(),
                    active_members: Vec::new(),
                });
            });
        },
    ] {
        ask_it(&mut rig, &a);
        rig.steps(3);
        wait(&mut rig);
        assert_eq!(session_question(&rig.app()), None, "in the main window");
        assert!(!main_has(&rig, WAITING));
        for key in [Key::Y, Key::Escape, Key::Enter] {
            rig.press_with(Modifiers::NONE, key);
        }
        let is_asked = |rig: &Rig| {
            view(rig, &a, |view| {
                !view.permission_queue.is_empty()
                    || view.pending_rollback.is_some()
                    || view.pending_forcecleanup.is_some()
            })
        };
        assert!(is_asked(&rig));
        // The shortcuts of the main window go on.
        let was_shown = rig.app().show_log;
        rig.press_with(Modifiers::ALT, Key::L);
        assert_ne!(rig.app().show_log, was_shown);
        rig.press_in(&windows[0], Modifiers::NONE, Key::N);
        rig.press_in(&windows[0], Modifiers::NONE, Key::Escape);
        assert!(!is_asked(&rig));
    }
}

#[test]
fn a_force_cleanup_and_a_rollback_block_only_their_window() {
    let (mut rig, [a, b, _], windows) = rig_with_windows();
    change(&mut rig, &a, |view| {
        view.pending_forcecleanup = Some(PendingForceCleanup {
            team_name: "team".to_string(),
            active_members: Vec::new(),
        });
    });
    let offer = rollback(&b);
    change(&mut rig, &b, |view| view.pending_rollback = Some(offer));
    rig.steps(3);
    let titles = [FORCE_CLEANUP_TITLE, ROLLBACK_TITLE];
    let shown = titles.map(|title| places(&rig, &windows, title));
    assert_eq!(shown, [[false, true, false], [false, false, true]]);
    rig.type_text("in c");
    assert_eq!(rig.app().session.input, "in c");
    rig.tear_off(PaneId::Log);
    assert!(!rig.windows.has_label(viewport_id(PaneId::Log), WAITING));
}

#[test]
fn a_question_and_a_plan_are_answered_in_the_window() {
    let (mut rig, [a, _, c], windows) = rig_with_windows();
    for id in [&a, &c] {
        let question = PendingQuestion::new(QuestionRequest {
            id: format!("question of {id}"),
            session_id: id.clone(),
            question: "Which one?".to_string(),
            options: vec!["first".to_string(), "second".to_string()],
            default_index: None,
            expire_at_ms: None,
            secret: false,
        });
        change(&mut rig, id, |view| view.questions.push(question));
    }
    rig.steps(3);
    let left = |rig: &Rig| [&a, &c].map(|id| view(rig, id, |view| view.questions.len()));
    rig.click_in(&windows[0], DISMISS);
    assert_eq!(left(&rig), [1, 1], "it has just come up");
    wait(&mut rig);
    rig.click_in(&windows[0], SELECT_OPTION);
    assert_eq!(left(&rig), [0, 1]);

    for id in [&a, &c] {
        change(&mut rig, id, |view| {
            view.questions.clear();
            view.plan_approval_pending = Some(PlanApprovalState {
                plan_text: "1. Do it".to_string(),
                anchor: None,
            });
        });
    }
    rig.steps(3);
    rig.click_in(&windows[0], REJECT);
    let has_plan = [&a, &c].map(|id| view(&rig, id, |view| view.plan_approval_pending.is_some()));
    assert_eq!(has_plan, [false, true]);
}

// ------------------------------------------------------------------- the title

/// The titles that the window `id` was given while the main one was not drawn.
fn new_titles(rig: &Rig, id: ViewportId) -> Vec<String> {
    let commands = rig.windows.commands(id).into_iter();
    commands
        .filter_map(|command| match command {
            ViewportCommand::Title(title) => Some(title),
            _ => None,
        })
        .collect()
}

/// Lets `ask_it` ask for something in the session `a`, then `answer` it there: the
/// title of the window says so meanwhile, also while the main window is not drawn.
fn title_follows(ask_it: impl Fn(&mut Rig, &str), answer: impl Fn(&mut Rig, &WindowKey)) {
    const PLAIN: &str = "codemason - The parser";
    const ASKS: &str = "codemason - The parser (answer needed)";
    let (mut rig, [a, ..], windows) = rig_with_windows();
    let id = viewport_id(&windows[0]);
    rig.run_in_window(&a, &["/session rename The parser"]);
    rig.steps(3);
    assert_eq!(rig.windows.title(id), PLAIN);
    ask_it(&mut rig, &a);
    rig.steps(12);
    assert_eq!(rig.windows.title(id), ASKS);
    wait(&mut rig);
    answer(&mut rig, &windows[0]);
    rig.steps(3);
    assert_eq!(rig.windows.title(id), PLAIN);
    // The other window has asked for nothing.
    let other = rig.windows.title(viewport_id(&windows[1]));
    assert!(!other.contains("answer needed"), "{other}");

    // The desktop does not draw the main window from here on.
    rig.windows.commands(id);
    ask_it(&mut rig, &a);
    rig.harness.ctx.request_repaint_of(ViewportId::ROOT);
    rig.wait_without_main();
    assert_eq!(new_titles(&rig, id), [ASKS]);
}

#[test]
fn an_answer_changes_the_title_without_the_main_window() {
    let (mut rig, [a, ..], windows) = rig_with_windows();
    let id = viewport_id(&windows[0]);
    let plain = rig.windows.title(id);
    change(&mut rig, &a, |view| {
        view.pending_rollback = Some(rollback(&a));
    });
    rig.steps(3);
    assert_ne!(rig.windows.title(id), plain);
    rig.windows.commands(id);
    rig.windows.push(id, press(Modifiers::NONE, Key::Escape));
    rig.wait_without_main();
    assert!(view(&rig, &a, |view| view.pending_rollback.is_none()));
    assert_eq!(new_titles(&rig, id), [plain]);
}

/// All windows are minimized, so none of them is drawn.
#[test]
fn a_question_changes_the_title_while_all_windows_are_hidden() {
    let (mut rig, [a, ..], windows) = rig_with_windows();
    let ids = [&windows[0], &windows[1]].map(viewport_id);
    let [id, other] = ids;
    rig.step_until("nothing runs", |app| !app.has_pending_work());
    let plain = rig.windows.title(id);
    let asks = format!("{plain} (answer needed)");
    let frames = ids.map(|id| rig.windows.frames(id));
    for id in ids {
        rig.windows.commands(id);
    }

    push_permission(&mut rig, &a);
    rig.harness.ctx.request_repaint_of(ViewportId::ROOT);
    assert!(rig.wait_hidden() > 0);
    assert_eq!(new_titles(&rig, id), [asks]);

    // It is said once, and nothing goes on because of it.
    rig.harness.ctx.request_repaint_of(ViewportId::ROOT);
    rig.wait_hidden();
    assert_eq!(new_titles(&rig, id), [""; 0]);
    assert_eq!(rig.wait_hidden(), 0, "the app is idle");

    change(&mut rig, &a, |view| view.permission_queue.clear());
    rig.harness.ctx.request_repaint_of(ViewportId::ROOT);
    rig.wait_hidden();
    assert_eq!(new_titles(&rig, id), [plain]);
    assert_eq!(new_titles(&rig, other), [""; 0]);
    assert_eq!(ids.map(|id| rig.windows.frames(id)), frames);
}

fn push_permission(rig: &mut Rig, id: &str) {
    let request = PermissionRequest {
        id: "one".to_string(),
        session_id: id.to_string(),
        permission: "bash".to_string(),
        patterns: vec!["ls".to_string()],
        metadata: serde_json::Value::Null,
        tool_call_id: None,
    };
    change(rig, id, |view| view.permission_queue.push_back(request));
}

#[test]
fn the_title_says_that_a_permission_is_needed() {
    title_follows(push_permission, |rig, window| {
        rig.press_in(window, Modifiers::NONE, Key::N);
    });
}

#[test]
fn the_title_says_that_a_question_waits() {
    let ask_it = |rig: &mut Rig, id: &str| {
        let question = PendingQuestion::new(QuestionRequest {
            id: "question".to_string(),
            session_id: id.to_string(),
            question: "Which one?".to_string(),
            options: vec!["first".to_string(), "second".to_string()],
            default_index: None,
            expire_at_ms: None,
            secret: false,
        });
        change(rig, id, |view| view.questions.push(question));
    };
    title_follows(ask_it, |rig, window| rig.click_in(window, SELECT_OPTION));
}

#[test]
fn the_title_says_that_a_plan_waits() {
    let ask_it = |rig: &mut Rig, id: &str| {
        change(rig, id, |view| {
            view.plan_approval_pending = Some(PlanApprovalState {
                plan_text: "1. Do it".to_string(),
                anchor: None,
            });
        });
    };
    title_follows(ask_it, |rig, window| rig.click_in(window, REJECT));
}

#[test]
fn the_title_says_that_a_rollback_is_offered() {
    let ask_it = |rig: &mut Rig, id: &str| {
        change(rig, id, |view| view.pending_rollback = Some(rollback(id)));
    };
    title_follows(ask_it, |rig, window| {
        rig.press_in(window, Modifiers::NONE, Key::Escape);
    });
}

#[test]
fn the_title_says_that_a_force_cleanup_waits() {
    let ask_it = |rig: &mut Rig, id: &str| {
        change(rig, id, |view| {
            view.pending_forcecleanup = Some(PendingForceCleanup {
                team_name: "team".to_string(),
                active_members: Vec::new(),
            });
        });
    };
    title_follows(ask_it, |rig, window| {
        rig.press_in(window, Modifiers::NONE, Key::Escape);
    });
}

#[test]
fn the_title_says_that_a_research_list_waits() {
    let ask_it = |rig: &mut Rig, id: &str| push_review(rig, id, "one");
    title_follows(ask_it, |rig, window| rig.click_in(window, CONTINUE_RUN));
}

// ------------------------------------------------- the dialogs of the application

#[test]
fn the_model_picker_opens_in_its_window_and_sets_its_model() {
    let (mut rig, [a, b, c], windows) = rig_with_windows();
    let models = |rig: &Rig| [&a, &b, &c].map(|id| view(rig, id, |it| it.selected_model.clone()));
    let before = models(&rig);
    open_model_picker(&mut rig, &windows[0]);
    assert_eq!(
        places(&rig, &windows, MODEL_PICKER_TITLE),
        [false, true, false]
    );

    // The other windows neither move in it nor choose.
    for key in [Key::ArrowDown, Key::Enter] {
        rig.press_with(Modifiers::NONE, key);
        rig.press_in(&windows[1], Modifiers::NONE, key);
    }
    assert_eq!(models(&rig), before);

    rig.press_in(&windows[0], Modifiers::NONE, Key::ArrowDown);
    rig.press_in(&windows[0], Modifiers::NONE, Key::Enter);
    let after = models(&rig);
    assert!(
        after[0].as_deref().is_some_and(|it| it.contains("two")),
        "{after:?}"
    );
    assert_eq!(after[1..], before[1..]);
    assert_eq!(selected(&rig), Some(c.clone()));
}

/// What the picker keeps in egui's memory exists once.
#[test]
fn the_other_windows_leave_the_filter_of_the_models_alone() {
    let (mut rig, _, windows) = rig_with_windows();
    open_model_picker(&mut rig, &windows[0]);
    let id = viewport_id(&windows[0]);
    rig.click_in(&windows[0], FILTER_LABEL);
    rig.type_in(&windows[0], "two");
    // Every window is drawn some more times.
    for window in &windows {
        rig.windows.push(viewport_id(window), Event::PointerGone);
    }
    rig.steps(5);
    assert!(!rig.windows.has_label_with(id, "one"));
    assert!(rig.windows.has_label_with(id, "two"));
    rig.press_in(&windows[0], Modifiers::NONE, Key::Enter);
    let model = rig.app_mut().with_entered_session(
        match &windows[0] {
            WindowKey::Session(id) => id,
            WindowKey::Panel(_) | WindowKey::Workflow(_) => unreachable!("it is a session"),
        },
        |app| app.session.selected_model.clone(),
    );
    assert!(model.flatten().is_some_and(|it| it.contains("two")));
}

#[test]
fn the_other_windows_are_dimmed_and_name_the_home() {
    let (mut rig, [_, b, c], windows) = rig_with_windows();
    rig.tear_off(PaneId::Log);
    let log = viewport_id(PaneId::Log);
    let [a_id, b_id] = [&windows[0], &windows[1]].map(viewport_id);
    rig.press_in(&windows[0], CTRL, Key::P);
    assert_eq!(places(&rig, &windows, PALETTE_TITLE), [false, true, false]);
    let note = note(&rig, &windows[0]);
    assert_eq!(places(&rig, &windows, &note), [true, false, true]);
    assert!(rig.windows.has_label(log, &note));
    assert!(!main_has(&rig, WAITING));

    // They take no key.
    rig.type_text("x");
    rig.type_in(&windows[1], "x");
    rig.press_with(Modifiers::NONE, Key::Escape);
    rig.press_in(&windows[1], Modifiers::NONE, Key::Escape);
    rig.press_in(PaneId::Log, Modifiers::NONE, Key::Escape);
    assert!(rig.app().palette.is_some());
    assert_eq!([&b, &c].map(|id| draft(&rig, id)), ["", ""]);

    // A click on each raises the home.
    rig.windows.commands(a_id);
    rig.click_in(&windows[1], &note);
    assert_eq!(rig.times_raised(a_id), 1);
    rig.click_in(PaneId::Log, &note);
    assert_eq!(rig.times_raised(a_id), 1);
    rig.harness.get_by_label(&note).click();
    rig.steps(3);
    assert_eq!(rig.times_raised(a_id), 1);
    assert_eq!(rig.times_raised(ViewportId::ROOT), 0);
    assert!(rig.app().palette.is_some());

    // The home gets the keys.
    rig.press_in(&windows[0], Modifiers::NONE, Key::Escape);
    assert!(rig.app().palette.is_none());
    assert_eq!(places(&rig, &windows, &note), [false; 3]);
    rig.type_in(&windows[1], "x");
    rig.type_text("x");
    assert_eq!([&b, &c].map(|id| draft(&rig, id)), ["x", "x"]);
    // And the prompt of the home the keyboard.
    rig.type_in(&windows[0], "x");
    assert!(
        rig.windows
            .is_focused(a_id, codemason_gui::shell::PROMPT_LABEL)
    );
    assert!(!rig.windows.has_label(b_id, WAITING));
}

/// The report viewer keeps its state once for all windows, and forgets it when it is
/// not in front. The question of another session does not take its place.
#[test]
fn a_question_elsewhere_leaves_the_state_of_a_dialog_alone() {
    let (mut rig, [a, _, c], windows) = rig_with_windows();
    let id = viewport_id(&windows[0]);
    let path = rig.dir.path().join("REPORT.md");
    rig.act(|app| {
        app.with_entered_session(&a, |app| {
            app.open_research_view("item".to_string(), path, "# Report".to_string());
        });
    });
    rig.steps(3);
    rig.press_in(&windows[0], CTRL, Key::F);
    rig.click_in(&windows[0], FIND_LABEL);
    rig.type_in(&windows[0], "zzz");
    assert!(rig.windows.has_label_with(id, "No matches"));
    ask(&mut rig, &c, "one");
    assert_eq!(waiting(&rig, &c), 1);
    assert!(rig.windows.has_label_with(id, "No matches"));
}

/// A dialog of the main window names it, as before.
#[test]
fn a_dialog_that_comes_up_by_itself_opens_in_the_main_window() {
    let (mut rig, _, windows) = rig_with_windows();
    focus(&mut rig, &windows, Some(&windows[0]));
    rig.act(|app| app.show_shortcuts = true);
    rig.steps(3);
    assert_eq!(
        places(&rig, &windows, SHORTCUTS_TITLE),
        [true, false, false]
    );
    assert_eq!(places(&rig, &windows, WAITING), [false, true, true]);
    assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
}

#[test]
fn closing_the_home_moves_the_dialog() {
    let (mut rig, [a, ..], windows) = rig_with_windows();
    focus(&mut rig, &windows, Some(&windows[0]));
    send(&mut rig, &windows[0], "/quit");
    assert_eq!(
        places(&rig, &windows, QUIT_CONFIRM_TITLE),
        [false, true, false]
    );
    rig.close_window(&windows[0]);
    assert!(!rig.app().has_session_window(&a));
    assert!(main_has(&rig, QUIT_CONFIRM_TITLE));
    assert!(rig.windows.has_label(viewport_id(&windows[1]), WAITING));
    assert!(rig.times_raised(ViewportId::ROOT) >= 1);
    rig.press_with(Modifiers::NONE, Key::Escape);
    assert!(!rig.app().quit_confirm_open);
}

/// The desktop does not draw the main window while it is minimized, but the dialog
/// must go on somewhere.
#[test]
fn closing_the_home_calls_for_a_minimized_main_window() {
    let (mut rig, _, windows) = rig_with_windows();
    focus(&mut rig, &windows, Some(&windows[0]));
    rig.press_in(&windows[0], CTRL, Key::P);
    rig.wait_without_main();
    rig.windows.commands(ViewportId::ROOT);
    rig.windows.ask_to_close(viewport_id(&windows[0]));
    rig.wait_without_main();
    assert!(takes_focus(&rig.windows.commands(ViewportId::ROOT)));
    assert!(rig.windows.has_label(viewport_id(&windows[1]), WAITING));
    rig.steps(3);
    assert!(main_has(&rig, PALETTE_TITLE));
}

#[test]
fn a_dialog_of_an_archived_session_moves_to_the_main_window() {
    let (mut rig, [a, ..], windows) = rig_with_windows();
    select(&mut rig, &a);
    rig.press_in(&windows[0], CTRL, Key::P);
    assert!(!main_has(&rig, PALETTE_TITLE));
    rig.command("/session archive");
    rig.steps(3);
    assert!(!rig.app().has_session_window(&a));
    assert!(main_has(&rig, PALETTE_TITLE));
    assert!(rig.windows.has_label(viewport_id(&windows[1]), WAITING));
    rig.press_with(Modifiers::NONE, Key::Escape);
    assert!(rig.app().palette.is_none());
}

#[test]
fn a_permission_does_not_hide_a_dialog_elsewhere() {
    let (mut rig, [a, b, c], windows) = rig_with_windows();
    rig.press_in(&windows[0], CTRL, Key::P);
    for id in [&b, &c] {
        ask(&mut rig, id, "one");
    }
    // A permission is a card in its session's transcript, so it hides nothing and
    // the palette stays where it is.
    assert_eq!(places(&rig, &windows, PALETTE_TITLE), [false, true, false]);
    // The cards are drawn in their transcripts, and the palette moves none of them.
    assert_eq!(
        places(&rig, &windows, PERMISSION_TITLE),
        [true, false, true]
    );
    wait(&mut rig);

    // The palette stops every other window: a `y` answers nothing in any of them.
    rig.press_in(&windows[1], Modifiers::NONE, Key::Y);
    rig.press_with(Modifiers::NONE, Key::Y);
    assert_eq!([&a, &b, &c].map(|id| waiting(&rig, id)), [0, 1, 1]);

    // Closing the palette gives the keys back: each window answers its own card.
    rig.press_in(&windows[0], Modifiers::NONE, Key::Escape);
    assert_eq!(places(&rig, &windows, PALETTE_TITLE), [false; 3]);
    rig.press_in(&windows[1], Modifiers::NONE, Key::Y);
    assert_eq!([&b, &c].map(|id| waiting(&rig, id)), [0, 1]);
    rig.press_with(Modifiers::NONE, Key::Y);
    assert_eq!([&b, &c].map(|id| waiting(&rig, id)), [0, 0]);
}

/// [`active`] is made of the two others, and the question of one session is no
/// dialog of the application.
#[test]
fn a_question_and_a_dialog_are_told_apart() {
    let mut app = support::make_app();
    let is = |app: &App| (active(app), session_question(app), app_dialog(app));
    assert_eq!(is(&app), (None, None, None));
    let question = Some(ActiveDialog::Rollback);
    app.session.pending_rollback = Some(rollback("s"));
    assert_eq!(is(&app), (question, question, None));
    // One that is served first, and one that is served after it.
    let shortcuts = Some(ActiveDialog::Shortcuts);
    app.show_shortcuts = true;
    assert_eq!(is(&app), (shortcuts, question, shortcuts));
    app.show_shortcuts = false;
    app.open_research_view("r".to_string(), "r.md".into(), String::new());
    let report = Some(ActiveDialog::ResearchView);
    assert_eq!(is(&app), (question, question, report));
    assert!(app.has_app_dialog());
    // The menu and the list of the queue take the keys of what is served later.
    app.queue_menu_open = true;
    assert_eq!(is(&app), (None, question, report));
    app.quit_confirm_open = true;
    let quit = Some(ActiveDialog::QuitConfirm);
    assert_eq!(is(&app), (quit, question, quit));
}

#[test]
fn quit_asks_in_the_window_where_it_was_typed() {
    let (mut rig, _, windows) = rig_with_windows();
    send(&mut rig, &windows[1], "/quit");
    assert_eq!(
        places(&rig, &windows, QUIT_CONFIRM_TITLE),
        [false, false, true]
    );
    let note = note(&rig, &windows[1]);
    assert_eq!(places(&rig, &windows, &note), [true, true, false]);
    rig.press_in(&windows[1], Modifiers::NONE, Key::Escape);
    assert!(!rig.app().quit_confirm_open);
    assert!(rig.app().is_running);
}

/// The person closes the main window while another one asks something: the question
/// is there, so that one comes to the front.
#[test]
fn closing_the_main_window_raises_the_home() {
    let (mut rig, _, windows) = rig_with_windows();
    focus(&mut rig, &windows, Some(&windows[0]));
    rig.press_in(&windows[0], CTRL, Key::P);
    focus(&mut rig, &windows, None);
    let input = rig.harness.input_mut();
    let main = input.viewports.entry(ViewportId::ROOT).or_default();
    main.events.push(egui::ViewportEvent::Close);
    rig.steps(3);
    assert_eq!(rig.times_raised(viewport_id(&windows[0])), 1);
    assert_eq!(
        places(&rig, &windows, QUIT_CONFIRM_TITLE),
        [false, true, false]
    );
}

// ---------------------------------------------------- what comes later than a key

#[test]
fn a_queued_command_opens_its_dialog_in_its_window() {
    let (mut rig, [a, ..], windows) = rig_with_windows();
    focus(&mut rig, &windows, Some(&windows[1]));
    queue(&mut rig, &a, "/quit");
    assert_eq!(
        places(&rig, &windows, QUIT_CONFIRM_TITLE),
        [false, true, false]
    );
    let sent = rig.windows.commands(viewport_id(&windows[0]));
    assert!(sent.contains(&ATTENTION), "{sent:?}");
    assert!(!takes_focus(&sent), "{sent:?}");
    for id in [ViewportId::ROOT, viewport_id(&windows[1])] {
        let sent = rig.windows.commands(id);
        assert!(
            !takes_focus(&sent) && !sent.contains(&ATTENTION),
            "{sent:?}"
        );
    }
}

#[test]
fn a_queued_command_opens_its_dialog_while_the_main_window_is_minimized() {
    let (mut rig, [a, ..], windows) = rig_with_windows();
    focus(&mut rig, &windows, Some(&windows[1]));
    rig.wait_without_main();
    rig.windows.commands(ViewportId::ROOT);
    rig.run_in_window(&a, &["/quit"]);
    rig.wait_without_main();
    let id = viewport_id(&windows[0]);
    assert!(rig.windows.has_label(id, QUIT_CONFIRM_TITLE));
    let sent = rig.windows.commands(id);
    assert!(sent.contains(&ATTENTION) && !takes_focus(&sent), "{sent:?}");
    let sent = rig.windows.commands(ViewportId::ROOT);
    assert!(
        !sent.contains(&ATTENTION) && !takes_focus(&sent),
        "{sent:?}"
    );
}

/// The dialog of a command that the main window runs is there.
#[test]
fn a_queued_command_of_the_main_window_opens_its_dialog_there() {
    let (mut rig, [a, ..], windows) = rig_with_windows();
    focus(&mut rig, &windows, Some(&windows[1]));
    queue(&mut rig, &a, &format!("/session delete {a}"));
    assert!(rig.app().has_app_dialog());
    assert_eq!(places(&rig, &windows, WAITING), [false, true, true]);
    let sent = rig.windows.commands(ViewportId::ROOT);
    assert!(sent.contains(&ATTENTION) && !takes_focus(&sent), "{sent:?}");
}

/// There is one place for a dialog, so a second one waits.
#[test]
fn a_queued_command_waits_for_the_dialog_of_another_window() {
    let (mut rig, [_, b, _], windows) = rig_with_windows();
    let queued = |rig: &Rig| view(rig, &b, |view| view.input_queue.len());
    rig.press_in(&windows[0], CTRL, Key::P);
    queue(&mut rig, &b, "/quit");
    assert_eq!(queued(&rig), 1);
    assert!(!rig.app().quit_confirm_open);
    rig.press_in(&windows[0], Modifiers::NONE, Key::Escape);
    look_at_queues(&mut rig);
    assert_eq!(queued(&rig), 0);
    assert_eq!(
        places(&rig, &windows, QUIT_CONFIRM_TITLE),
        [false, false, true]
    );
    rig.press_in(&windows[1], Modifiers::NONE, Key::Escape);

    // The dialogs of the frontend count too.
    about::open(&rig.harness.ctx);
    rig.steps(3);
    assert!(main_has(&rig, ABOUT_TITLE));
    queue(&mut rig, &b, "/quit");
    assert_eq!(queued(&rig), 1);
    rig.press_with(Modifiers::NONE, Key::Escape);
    look_at_queues(&mut rig);
    assert_eq!(queued(&rig), 0);
    assert_eq!(
        places(&rig, &windows, QUIT_CONFIRM_TITLE),
        [false, false, true]
    );
}

#[test]
fn a_research_report_opens_in_the_window_that_asked() {
    let (mut rig, [a, ..], windows) = rig_with_windows();
    let path = rig.dir.path().join("REPORT.md");
    std::fs::write(&path, "# Report\n").expect("report");
    let mut events = rig.app().event_bus.subscribe();
    rig.act(|app| {
        app.with_entered_session(&a, |app| app.research_open_deck_from_menu("item", &path));
    });
    let event = loop {
        let event = events.blocking_recv().expect("an event");
        if matches!(
            event,
            codemason_agent::event::Event::OpenResearchView { .. }
        ) {
            break event;
        }
    };
    rig.agent.send(event).expect("the window listens");
    rig.steps(5);
    let title = format!("{RESEARCH_VIEW_TITLE}: item");
    assert_eq!(places(&rig, &windows, &title), [false, true, false]);
    rig.press_in(&windows[0], Modifiers::NONE, Key::Escape);
    assert!(rig.app().research_view.is_none());
}

// ------------------------------------------------------------ keys and questions

/// A click at `pos`, as events of one frame.
fn click(pos: egui::Pos2) -> [Event; 3] {
    let button = |pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    [Event::PointerMoved(pos), button(true), button(false)]
}

/// Draws one frame of each window, with `events` in that of `window`, or in the
/// main one.
fn frame_with(rig: &mut Rig, window: Option<&WindowKey>, events: &[Event]) {
    for event in events {
        match window {
            Some(window) => rig.windows.push(viewport_id(window), event.clone()),
            None => rig.harness.input_mut().events.push(event.clone()),
        }
    }
    rig.steps(1);
}

#[test]
fn a_key_typed_before_the_question_was_seen_does_not_answer_it() {
    let (mut rig, [a, ..], windows) = rig_with_windows();
    let enter = press(Modifiers::NONE, Key::Enter);
    let has_offer = |rig: &Rig| view(rig, &a, |view| view.pending_rollback.is_some());
    // The answer delay is only for the permission and the inline questions.
    let offer = rollback(&a);
    change(&mut rig, &a, |view| view.pending_rollback = Some(offer));
    frame_with(&mut rig, Some(&windows[0]), std::slice::from_ref(&enter));
    assert!(has_offer(&rig), "it came up in this frame");
    frame_with(&mut rig, Some(&windows[0]), &[enter]);
    rig.steps(2);
    assert!(!has_offer(&rig));

    // A permission counts from when it is drawn, however long it has waited.
    ask(&mut rig, &a, "one");
    rig.press_in(&windows[0], Modifiers::NONE, Key::Y);
    assert_eq!(waiting(&rig, &a), 1);
    wait(&mut rig);
    rig.press_in(&windows[0], Modifiers::NONE, Key::Y);
    assert_eq!(waiting(&rig, &a), 0);
}

/// The same in the main window, for a dialog that an event brings.
#[test]
fn a_key_in_the_frame_of_an_event_does_not_close_its_dialog() {
    let (mut rig, _, _) = rig_with_windows();
    let event = codemason_agent::event::Event::OpenResearchView {
        name: "item".to_string(),
        path: "REPORT.md".into(),
        markdown: "# Report".to_string(),
    };
    rig.agent.send(event).expect("the window listens");
    let escape = press(Modifiers::NONE, Key::Escape);
    frame_with(&mut rig, None, std::slice::from_ref(&escape));
    assert!(rig.app().research_view.is_some());
    frame_with(&mut rig, None, &[escape]);
    assert!(rig.app().research_view.is_none());
}

/// The buttons of the next request are where those of the answered one were.
#[test]
fn a_click_before_the_question_was_seen_does_not_answer_it() {
    let (mut rig, [a, ..], windows) = rig_with_windows();
    let id = viewport_id(&windows[0]);
    ask(&mut rig, &a, "one");
    ask(&mut rig, &a, "two");
    wait(&mut rig);
    rig.windows.click(id, ALLOW);
    rig.steps(1);
    assert_eq!(waiting(&rig, &a), 1);
    rig.windows.click(id, ALLOW);
    rig.steps(1);
    assert_eq!(waiting(&rig, &a), 1);
    wait(&mut rig);
    rig.windows.click(id, ALLOW);
    rig.steps(3);
    assert_eq!(waiting(&rig, &a), 0);
}

/// Closing one brings up what was behind it.
#[test]
fn the_key_after_the_one_that_closes_a_dialog_answers_no_question() {
    for in_window in [true, false] {
        let (mut rig, [a, _, c], windows) = rig_with_windows();
        let (id, window) = if in_window {
            (&a, Some(&windows[0]))
        } else {
            (&c, None)
        };
        frame_with(&mut rig, window, &[press(CTRL, Key::P)]);
        rig.steps(2);
        let offer = rollback(id);
        change(&mut rig, id, |view| view.pending_rollback = Some(offer));
        rig.steps(3);
        assert!(rig.app().palette.is_some());
        let keys = [Key::Escape, Key::Enter].map(|it| press(Modifiers::NONE, it));
        frame_with(&mut rig, window, &keys);
        rig.steps(2);
        assert!(rig.app().palette.is_none());
        let has_offer = view(&rig, id, |view| view.pending_rollback.is_some());
        assert!(has_offer, "in a window: {in_window}");
    }
}

/// What a person types after the key that opens a dialog is for the dialog.
#[test]
fn a_dialog_that_a_key_opens_gets_what_follows() {
    let (mut rig, [a, ..], windows) = rig_with_windows();
    frame_with(&mut rig, Some(&windows[0]), &[press(CTRL, Key::P)]);
    let text = Event::Text("quit".to_string());
    frame_with(&mut rig, Some(&windows[0]), &[text]);
    rig.steps(3);
    assert_eq!(draft(&rig, &a), "");
    let query = rig.app().palette.as_ref().map(|it| it.query.clone());
    assert_eq!(query.as_deref(), Some("quit"));
}

// ------------------------------------------- dialogs that are bound to their session

/// The dialogs that act on the current session or its folder close with their home.
#[test]
fn a_dialog_bound_to_its_session_closes_with_the_home() {
    let (mut rig, [a, b, c], windows) = rig_with_windows();
    rig.type_text("draft of c");
    let model = |rig: &Rig| view(rig, &c, |it| it.selected_model.clone());
    let before = model(&rig);

    open_model_picker(&mut rig, &windows[0]);
    rig.press_in(&windows[0], Modifiers::NONE, Key::ArrowDown);
    rig.close_window(&windows[0]);
    assert!(!main_has(&rig, MODEL_PICKER_TITLE));
    assert!(rig.app().provider_setup.is_none());
    rig.act(|app| app.input_history = vec!["from the history".to_string()]);
    send(&mut rig, &windows[1], "/history");
    assert!(rig.app().history_picker.is_some());
    rig.close_window(&windows[1]);
    assert!(rig.app().history_picker.is_none());
    // The stores install into the project of the session.
    for (id, is_connectors) in [(&a, true), (&b, false)] {
        let window = rig.tear_off_session(id);
        rig.act(|app| {
            app.with_entered_session(id, |app| {
                if is_connectors {
                    app.connector_store = Some(CatalogueBrowser::new("typed", false));
                } else {
                    let browser = PluginStoreBrowser::new(StoreKind::Codex, "typed", false);
                    app.plugin_store = Some(browser);
                }
            });
        });
        rig.steps(3);
        assert!(rig.app().has_app_dialog());
        rig.close_window(&window);
        assert!(!rig.app().has_app_dialog(), "connectors: {is_connectors}");
    }
    // The main window has not come to the front for them.
    assert_eq!(rig.times_raised(ViewportId::ROOT), 0);
    assert_eq!(model(&rig), before);
    assert_eq!(draft(&rig, &c), "draft of c");
}

/// The view of a teammate's output closes in the session that had chosen the teammate.
#[test]
fn closing_the_home_of_an_output_view_leaves_the_choice_of_another_session() {
    let (mut rig, [a, _, c], windows) = rig_with_windows();
    change(&mut rig, &c, |view| {
        view.selected_agent_session_id = Some("mate of c".to_string());
    });
    rig.act(|app| {
        app.with_entered_session(&a, |app| {
            let mate = Some("mate of a".to_string());
            app.open_output_view_team_member("t".into(), "m".into(), "Mate".into(), mate);
        });
    });
    rig.steps(3);
    let chosen = |rig: &Rig, id: &str| view(rig, id, |it| it.selected_agent_session_id.clone());
    assert_eq!(chosen(&rig, &a).as_deref(), Some("mate of a"));
    rig.close_window(&windows[0]);
    assert!(rig.app().output_view.is_none());
    assert_eq!(chosen(&rig, &a), None);
    assert_eq!(chosen(&rig, &c).as_deref(), Some("mate of c"));
}

/// The project whose memory the question names, not the one that is selected.
#[test]
fn clearing_the_memory_of_a_closed_window_clears_no_other_project() {
    let mut rig = rig();
    let folder = rig.app().cwd_path.join("other");
    std::fs::create_dir_all(&folder).expect("folder");
    let git = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&folder)
        .output();
    assert!(git.expect("git runs").status.success());
    let [a] = open_sessions(&mut rig, ["a"]);
    rig.act(|app| app.open_new_session_in(folder.clone()).expect("session"));
    let window = rig.tear_off_session(&a);
    let count = |rig: &Rig| rig.app().storage.count_memories().expect("count");
    rig.act(|app| {
        let scope = app.storage.memory_scope(&folder);
        let first = app.storage.memory_scope(folder.parent().expect("parent"));
        assert_ne!(scope.project_id, first.project_id);
        let place = folder.display().to_string();
        app.storage
            .create_memory(
                "kept",
                "fact",
                "test",
                0.9,
                &place,
                &scope.project_id,
                "",
                &[],
            )
            .expect("memory");
    });
    assert_eq!(count(&rig), 1);
    send(&mut rig, &window, "/memory clear");
    assert!(rig.app().memory_clear_confirm_open);
    rig.close_window(&window);
    assert!(!rig.app().memory_clear_confirm_open);
    rig.press_with(Modifiers::NONE, Key::ArrowLeft);
    rig.press_with(Modifiers::NONE, Key::Enter);
    assert_eq!(count(&rig), 1);
}

/// It goes on where the same session is shown.
#[test]
fn a_bound_dialog_moves_to_the_main_window_that_shows_its_session() {
    let (mut rig, [a, b, _], windows) = rig_with_windows();
    select(&mut rig, &a);
    open_model_picker(&mut rig, &windows[0]);
    rig.close_window(&windows[0]);
    assert!(main_has(&rig, MODEL_PICKER_TITLE));
    rig.press_with(Modifiers::NONE, Key::ArrowDown);
    rig.press_with(Modifiers::NONE, Key::Enter);
    let models = [&a, &b].map(|id| view(&rig, id, |it| it.selected_model.clone()));
    assert!(models[0].as_deref().is_some_and(|it| it.contains("two")));
    assert!(!models[1].as_deref().is_some_and(|it| it.contains("two")));
}

/// A session can select itself, such as one whose worktree is ready.
#[test]
fn a_bound_dialog_closes_when_the_selection_changes_under_it() {
    let (mut rig, [.., c], windows) = rig_with_windows();
    let folder = rig.app().cwd_path.clone();
    let select_new = |rig: &mut Rig| {
        rig.act(|app| app.open_new_session_in(folder.clone()).expect("session"));
        rig.steps(3);
    };
    // Also when it was opened just before.
    rig.act(|app| {
        app.open_memory_clear_confirm();
        app.open_new_session_in(folder.clone()).expect("session");
    });
    rig.steps(3);
    assert_ne!(selected(&rig), Some(c));
    assert!(!rig.app().memory_clear_confirm_open);

    // The dialogs that the App does not know.
    swarm::open(&rig.harness.ctx);
    rig.steps(3);
    assert!(main_has(&rig, SWARM_TITLE));
    select_new(&mut rig);
    assert!(!main_has(&rig, SWARM_TITLE));

    // Its cards offer the agents of the session's project, and run and open there.
    let ctx = rig.harness.ctx.clone();
    scheduled::open(&ctx, &rig.app());
    rig.steps(3);
    assert!(scheduled::is_open(&ctx));
    select_new(&mut rig);
    assert!(!scheduled::is_open(&ctx));

    // What to remove is chosen for the session that gets the report. A pass that runs
    // already goes on.
    cleanup::open_with(&rig.harness.ctx, Vec::new());
    rig.steps(3);
    assert!(cleanup::is_open(&rig.harness.ctx));
    select_new(&mut rig);
    assert!(!cleanup::is_open(&rig.harness.ctx));
    let report = CleanupReport {
        removed: Vec::new(),
        skipped: Vec::new(),
    };
    cleanup_progress::finish(&rig.harness.ctx, report);
    rig.steps(3);
    select_new(&mut rig);
    assert!(cleanup_progress::is_open(&rig.harness.ctx));
    rig.press_with(Modifiers::NONE, Key::Escape);
    assert!(!cleanup_progress::is_open(&rig.harness.ctx));

    // One that is about the whole program stays.
    about::open(&rig.harness.ctx);
    rig.steps(3);
    select_new(&mut rig);
    assert!(main_has(&rig, ABOUT_TITLE));
    rig.press_with(Modifiers::NONE, Key::Escape);
    // And so does one in the window of another session.
    open_model_picker(&mut rig, &windows[0]);
    select_new(&mut rig);
    assert_eq!(
        places(&rig, &windows, MODEL_PICKER_TITLE),
        [false, true, false]
    );
}

// --------------------------------------------------------- the review of a research

/// Lets the research `name` of the session `id` wait for its list to be checked.
fn review(rig: &mut Rig, id: &str, name: &str) {
    push_review(rig, id, name);
    // More than the screen waits for after a key.
    rig.steps(12);
}

/// [`review`], and draws nothing yet.
fn push_review(rig: &mut Rig, id: &str, name: &str) {
    let plan = RecipePlan {
        kind: ResearchKind::Track,
        ranked_by: String::new(),
        alternatives: Vec::new(),
        also_seen: Vec::new(),
        item_kind: format!("kind of {name}"),
        properties: vec![Property::named("Version")],
    };
    let waiting = PendingReview {
        name: name.to_string(),
        topic: format!("topic of {name}"),
        plan,
        deadline: None,
        session_id: Some(id.to_string()),
    };
    rig.act(|app| app.research_reviews.push(waiting));
}

#[test]
fn a_research_review_opens_in_the_window_of_its_session() {
    let (mut rig, [a, _, c], windows) = rig_with_windows();
    review(&mut rig, &a, "one");
    assert_eq!(places(&rig, &windows, TRACK_TITLE), [false, true, false]);
    // It stops no other window.
    assert_eq!(places(&rig, &windows, WAITING), [false; 3]);
    rig.type_text("in c");
    assert_eq!(draft(&rig, &c), "in c");
    // Also when its session is the selected one.
    select(&mut rig, &a);
    rig.steps(12);
    assert_eq!(places(&rig, &windows, TRACK_TITLE), [false, true, false]);
    // It goes to the main window with its session.
    rig.close_window(&windows[0]);
    rig.steps(12);
    assert!(main_has(&rig, TRACK_TITLE));
}

#[test]
fn the_card_of_a_run_opens_its_review_in_the_window() {
    let (mut rig, [a, ..], windows) = rig_with_windows();
    rig.act(|app| {
        app.with_entered_session(&a, |app| {
            let run = ResearchProgress::new("one", "topic of one");
            app.begin_research_progress(run.with_kind(ResearchKind::Track));
        });
    });
    review(&mut rig, &a, "one");
    rig.click_in(&windows[0], HIDE);
    rig.steps(12);
    assert_eq!(places(&rig, &windows, TRACK_TITLE), [false; 3]);
    rig.click_in(&windows[0], REVIEW_LIST_LABEL);
    assert_eq!(places(&rig, &windows, TRACK_TITLE), [false, true, false]);
}

/// Each keeps what is typed and not added, also while the other one is worked on.
#[test]
fn two_research_reviews_keep_their_own_state() {
    let (mut rig, [a, b, _], windows) = rig_with_windows();
    review(&mut rig, &a, "one");
    review(&mut rig, &b, "two");
    assert_eq!(places(&rig, &windows, TRACK_TITLE), [false, true, true]);
    for (window, text) in windows.iter().zip(["for one", "for two"]) {
        rig.click_in(window, ADD_DETAIL);
        rig.steps(2);
        rig.type_in(window, text);
    }
    let typed = [&windows[0], &windows[1]].map(|it| {
        rig.windows
            .value(viewport_id(it), Role::TextInput, NEW_DETAIL)
    });
    assert_eq!(
        typed.each_ref().map(Option::as_deref),
        [Some("for one"), Some("for two")]
    );
    rig.click_in(&windows[1], CONTINUE_RUN);
    rig.steps(12);
    let left: Vec<String> = (rig.app().research_reviews.iter())
        .map(|it| it.name.clone())
        .collect();
    assert_eq!(left, ["one"]);
    let id = viewport_id(&windows[0]);
    let typed = rig.windows.value(id, Role::TextInput, NEW_DETAIL);
    assert_eq!(typed.as_deref(), Some("for one"));
    // And in the main window, when the other one closes.
    select(&mut rig, &a);
    rig.close_window(&windows[0]);
    rig.steps(12);
    let field = rig
        .harness
        .get_by_role_and_label(Role::TextInput, NEW_DETAIL);
    assert_eq!(field.value().as_deref(), Some("for one"));
}

/// A window that is opened again starts anew, however the one before was closed.
#[test]
fn a_new_window_does_not_show_the_review_of_the_one_before() {
    const ENDED: &str = "This run no longer waits for your check.";
    for is_closed_session in [false, true] {
        let (mut rig, [a, ..], windows) = rig_with_windows();
        review(&mut rig, &a, "one");
        assert_eq!(places(&rig, &windows, TRACK_TITLE), [false, true, false]);
        select(&mut rig, &a);
        if is_closed_session {
            // That lets the run go on.
            rig.command("/session close");
            look_at_queues(&mut rig);
            assert!(!rig.app().has_session_window(&a));
            select(&mut rig, &a);
        } else {
            rig.close_window(&windows[0]);
            rig.steps(12);
            rig.harness.get_by_label(CONTINUE_RUN).click();
            rig.steps(2);
        }
        assert_eq!(rig.app().research_reviews.len(), 0);
        rig.tear_off_session(&a);
        let id = viewport_id(&windows[0]);
        assert!(
            !rig.windows.has_label(id, ENDED),
            "session closed: {is_closed_session}"
        );
    }
}

// ------------------------------------------------------- the questions nobody has seen

/// The selected session has no window, so its queue goes on in the main one.
#[test]
fn a_queued_command_of_the_selected_session_only_calls_for_attention() {
    let (mut rig, [.., c], windows) = rig_with_windows();
    focus(&mut rig, &windows, Some(&windows[0]));
    queue(&mut rig, &c, "/quit");
    assert_eq!(
        places(&rig, &windows, QUIT_CONFIRM_TITLE),
        [true, false, false]
    );
    let sent = rig.windows.commands(ViewportId::ROOT);
    assert!(sent.contains(&ATTENTION) && !takes_focus(&sent), "{sent:?}");
}

/// Closing the window of the selected session brings its question to the main one.
#[test]
fn a_key_while_the_window_closes_does_not_answer_its_question() {
    let (mut rig, [a, ..], windows) = rig_with_windows();
    select(&mut rig, &a);
    let offer = rollback(&a);
    change(&mut rig, &a, |view| view.pending_rollback = Some(offer));
    rig.steps(3);
    rig.windows.ask_to_close(viewport_id(&windows[0]));
    // The window is drawn after the main one, which takes it away in its next frame.
    rig.steps(1);
    let enter = press(Modifiers::NONE, Key::Enter);
    let has_offer = |rig: &Rig| view(rig, &a, |view| view.pending_rollback.is_some());
    assert!(!main_has(&rig, ROLLBACK_TITLE));
    frame_with(&mut rig, None, std::slice::from_ref(&enter));
    assert!(!rig.app().has_session_window(&a));
    assert!(has_offer(&rig), "it was not on the screen");
    rig.steps(1);
    frame_with(&mut rig, None, &[enter]);
    rig.steps(2);
    assert!(!has_offer(&rig));
}

/// Rolling back has no answer delay. A button runs after its dialog is drawn, so what it
/// uncovers is not on the screen yet.
#[test]
fn a_key_after_the_click_that_uncovers_an_offer_does_not_answer_it() {
    for in_window in [true, false] {
        let (mut rig, [a, _, c], windows) = rig_with_windows();
        let id = if in_window { &a } else { &c };
        let window = in_window.then_some(&windows[0]);
        let offer = rollback(id);
        change(&mut rig, id, |view| {
            view.pending_rollback = Some(offer);
            view.pending_forcecleanup = Some(PendingForceCleanup {
                team_name: "team".to_string(),
                active_members: Vec::new(),
            });
        });
        rig.steps(5);
        let pos = match window {
            Some(it) => rig
                .windows
                .rect(viewport_id(it), Role::Button, CONFIRM)
                .center(),
            None => rig.harness.get_by_label(CONFIRM).rect().center(),
        };
        let enter = press(Modifiers::NONE, Key::Enter);
        let has_offer = |rig: &Rig| view(rig, id, |view| view.pending_rollback.is_some());
        frame_with(&mut rig, window, &click(pos));
        assert!(view(&rig, id, |view| view.pending_forcecleanup.is_none()));
        frame_with(&mut rig, window, std::slice::from_ref(&enter));
        rig.steps(2);
        assert!(has_offer(&rig), "in a window: {in_window}");
        frame_with(&mut rig, window, &[enter]);
        rig.steps(2);
        assert!(!has_offer(&rig), "in a window: {in_window}");
    }
}

/// A notice in the place of another one is a new one, and its button is the same.
#[test]
fn what_was_meant_for_a_notice_does_not_close_the_next_one() {
    let (mut rig, [a, ..], windows) = rig_with_windows();
    let window = Some(&windows[0]);
    let notice = |rig: &mut Rig, text: &str| {
        rig.act(|app| {
            app.with_entered_session(&a, |app| {
                app.notice_message = text.to_string();
                app.notice_open = true;
            });
        });
    };
    notice(&mut rig, "one");
    rig.steps(5);
    let id = viewport_id(&windows[0]);
    let pos = rig.windows.rect(id, Role::Button, NOTICE_OK).center();
    let click = click(pos);
    notice(&mut rig, "two");
    frame_with(&mut rig, window, &click);
    assert!(rig.app().notice_open, "the click");
    notice(&mut rig, "three");
    let enter = press(Modifiers::NONE, Key::Enter);
    frame_with(&mut rig, window, &[enter]);
    assert!(rig.app().notice_open, "the key");
    frame_with(&mut rig, window, &click);
    rig.steps(1);
    assert!(!rig.app().notice_open);
}

/// So is an overlay over another one.
#[test]
fn a_key_for_an_overlay_does_not_close_the_next_one() {
    let (mut rig, _, windows) = rig_with_windows();
    let ctx = rig.harness.ctx.clone();
    // The home of what is open.
    rig.press_in(&windows[0], CTRL, Key::P);
    about::open(&ctx);
    rig.app_mut().palette = None;
    rig.steps(3);
    assert_eq!(places(&rig, &windows, ABOUT_TITLE), [false, true, false]);
    let escape = press(Modifiers::NONE, Key::Escape);
    swarm::open(&ctx);
    frame_with(&mut rig, Some(&windows[0]), std::slice::from_ref(&escape));
    assert!(about::is_open(&ctx) && swarm::is_open(&ctx));
    frame_with(&mut rig, Some(&windows[0]), &[escape]);
    assert!(!(about::is_open(&ctx) && swarm::is_open(&ctx)));
}

/// The menu of the session list is no dialog, so it brings nothing to other windows.
#[test]
fn the_loading_of_models_is_shown_once() {
    let (mut rig, _, windows) = rig_with_windows();
    rig.act(|app| {
        app.model_loading_state = Some(ModelLoadingState {
            provider_id: "test".to_string(),
            provider_name: "test".to_string(),
            started_at: Instant::now(),
        });
        assert!((0..9).any(|row| sessions_sidebar_state::open_row_menu(app, row)));
    });
    rig.steps(3);
    assert!(rig.app().sidebar.menu.is_some());
    assert_eq!(places(&rig, &windows, LOADING_LABEL), [true, false, false]);
}

// ------------------------------------------------------------------------- frames

#[test]
fn a_dialog_in_a_window_causes_no_redraw() {
    let (mut rig, [a, ..], windows) = rig_with_windows();
    // The cursor of a text field that has the keyboard blinks.
    let ctx = rig.harness.ctx.clone();
    ctx.all_styles_mut(|style| style.visuals.text_cursor.blink = false);
    let is_idle = |rig: &mut Rig, what: &str| {
        rig.step_until("nothing runs", |app| !app.has_pending_work());
        rig.steps(20);
        for window in &windows {
            let id = viewport_id(window);
            let delay = rig.windows.repaint_delay(id);
            assert!(delay >= Duration::from_secs(1), "{what}: {delay:?}");
            let frames = rig.windows.frames(id);
            for _ in 0..3 {
                rig.wait_without_main();
            }
            assert_eq!(rig.windows.frames(id), frames, "{what}");
        }
    };
    send(&mut rig, &windows[0], "/quit");
    is_idle(&mut rig, "a dialog");
    rig.press_in(&windows[0], Modifiers::NONE, Key::Escape);
    let offer = rollback(&a);
    change(&mut rig, &a, |view| view.pending_rollback = Some(offer));
    is_idle(&mut rig, "a question");
}
