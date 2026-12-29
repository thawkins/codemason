//! Keys, shortcuts and dialogs while panels have windows of their own.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use codemason_app_core::app::research_plan::PendingPlan;
use codemason_app_core::app::workflow_editor::Question;
use codemason_app_core::app::{
    App, PERMISSION_ANSWER_DELAY, RollbackOfferState, workflow_work_is_done_for_tests,
};
use codemason_app_core::diff_view::DiffLayout;
use codemason_app_core::sessions_sidebar_state::{SidebarRow, build_rows};
use codemason_app_core::workflow_editor::Edit;
use codemason_config::permission::PermissionRequest;
use codemason_gui::dialogs::research_plan::START_RESEARCH;
use codemason_gui::dialogs::{self, ActiveDialog, blocks_panel_windows};
use codemason_gui::dock::PaneId;
use codemason_gui::panel_windows::{WAITING, WindowKey, viewport_id};
use codemason_gui::panels::diff::MARK_REVIEWED;
use codemason_gui::panels::memory::EDIT;
use codemason_gui::panels::prompt::prompt_id;
use codemason_gui::panels::workflow_editor::{ADD_AGENT, NAME_LABEL, RUN, STEPS_LABEL, settings};
use codemason_gui::shell::PROMPT_LABEL;
use craft_ui::docking::PanelState;
use egui::accesskit::Role;
use egui::{Event, ImeEvent, Key, Modifiers, ViewportCommand, ViewportId};
use egui_kittest::kittest::Queryable;
use rig::{CTRL, Rig, open_sessions, press, rig, selected};

/// A request to run a command.
fn permission_request() -> PermissionRequest {
    PermissionRequest {
        id: "request".to_string(),
        session_id: "session".to_string(),
        permission: "bash".to_string(),
        patterns: vec!["ls".to_string()],
        metadata: serde_json::Value::Null,
        tool_call_id: None,
    }
}

/// A permission request that waits for an answer, and can be answered.
fn ask_for_permission(rig: &mut Rig) {
    rig.act(|app| app.session.permission_queue.push_back(permission_request()));
    rig.steps(2);
    rig.app_mut()
        .advance_permission_clock_for_tests(PERMISSION_ANSWER_DELAY);
    rig.steps(2);
}

/// Stores memories in the project of the rig, and tears the panel off.
fn rig_with_memories() -> Rig {
    let mut rig = rig();
    rig.act(|app| {
        let project = app.cwd_path.to_string_lossy().to_string();
        let id = app.storage.memory_scope(&app.cwd_path).project_id;
        for text in ["one", "two", "three"] {
            app.storage
                .create_memory(text, "fact", "test", 0.7, &project, &id, "", &[])
                .expect("memory");
        }
        app.memory_cache_dirty = true;
    });
    rig.tear_off(PaneId::Memory);
    assert_eq!(rig.app().memory_cache_entries.len(), 3);
    rig
}

/// How many steps the workflow in `window` has.
fn steps_in(rig: &Rig, window: &WindowKey) -> usize {
    rig.read_in(window, |document| document.workflow().steps.len())
}

/// The description of the workflow in `window`.
fn description_in(rig: &Rig, window: &WindowKey) -> String {
    rig.read_in(window, |document| document.workflow().description.clone())
}

fn is_prompt_focused(rig: &Rig) -> bool {
    let prompt = rig
        .harness
        .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL);
    prompt.is_focused()
}

// ------------------------------------------------------------ keys of a window

#[test]
fn typing_in_a_panel_window_leaves_the_draft() {
    let mut rig = rig();
    rig.type_text("abc");
    rig.tear_off(PaneId::Log);
    let log = viewport_id(PaneId::Log);
    let agent = rig.app().session.agent_name.clone();
    let messages = rig.app().session.messages.len();
    let image = egui::ColorImage::filled([1, 1], egui::Color32::RED);
    for event in [
        Event::Text("x".into()),
        Event::Paste("pasted".into()),
        Event::PasteImage(Arc::new(image)),
        Event::Ime(ImeEvent::Commit("ime".into())),
        Event::Cut,
    ] {
        rig.windows.push(log, event);
        rig.steps(2);
    }
    for (modifiers, key) in [
        (Modifiers::NONE, Key::Backspace),
        (Modifiers::NONE, Key::Delete),
        (Modifiers::NONE, Key::Enter),
        (Modifiers::ALT, Key::Enter),
        (Modifiers::NONE, Key::Tab),
        (Modifiers::NONE, Key::ArrowUp),
        (CTRL, Key::V),
        (CTRL, Key::U),
        (Modifiers::ALT, Key::V),
    ] {
        rig.press_in(PaneId::Log, modifiers, key);
    }
    let app = rig.app();
    assert_eq!(app.session.input, "abc");
    assert_eq!(
        app.session.pending_attachments,
        [] as [std::path::PathBuf; 0]
    );
    assert_eq!(app.session.agent_name, agent);
    assert_eq!(app.session.messages.len(), messages);
    assert!(!app.show_shortcuts);
}

#[test]
fn escape_in_a_panel_window_stops_no_turn_and_closes_no_menu() {
    let mut rig = rig();
    rig.tear_off(PaneId::Log);
    rig.type_text("/");
    assert!(rig.app().slash_menu.is_some());
    rig.press_in(PaneId::Log, Modifiers::NONE, Key::Escape);
    assert!(rig.app().slash_menu.is_some(), "the menu is the prompt's");
    rig.press_with(Modifiers::NONE, Key::Escape);
    assert!(rig.app().slash_menu.is_none());

    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    rig.app_mut().session.is_processing = true;
    rig.app_mut().session.cancel_flag = Some(Arc::clone(&cancel));
    rig.press_in(PaneId::Log, Modifiers::NONE, Key::Escape);
    assert!(!cancel.load(std::sync::atomic::Ordering::Relaxed));
}

#[test]
fn a_permission_request_is_not_answered_from_a_panel_window() {
    let mut rig = rig();
    rig.tear_off(PaneId::Tasks);
    ask_for_permission(&mut rig);
    rig.times_raised(ViewportId::ROOT);
    for key in [Key::Y, Key::A, Key::N, Key::Enter, Key::Escape] {
        rig.press_in(PaneId::Tasks, Modifiers::NONE, key);
        assert_eq!(rig.app().session.permission_queue.len(), 1, "{key:?}");
    }
    let tasks = viewport_id(PaneId::Tasks);
    assert!(!rig.windows.has_label(tasks, WAITING));
    assert_eq!(rig.times_raised(ViewportId::ROOT), 0);

    // That it could have been answered.
    rig.press_with(Modifiers::NONE, Key::Y);
    assert!(rig.app().session.permission_queue.is_empty());
}

#[test]
fn a_permission_request_leaves_a_field_and_the_keys_of_the_workflow_alone() {
    let mut rig = rig();
    rig.open_flow();
    let workflow = rig.tear_off_workflow();
    ask_for_permission(&mut rig);
    let steps = steps_in(&rig, &workflow);
    rig.click_in(&workflow, ADD_AGENT);
    assert_eq!(steps_in(&rig, &workflow), steps + 1);
    rig.press_in(&workflow, CTRL, Key::Z);
    assert_eq!(steps_in(&rig, &workflow), steps);

    rig.press_in(&workflow, Modifiers::NONE, Key::Escape);
    rig.press_in(&workflow, Modifiers::NONE, Key::Escape);
    rig.click_in(&workflow, settings::DESCRIPTION);
    let before = description_in(&rig, &workflow);
    rig.press_in(&workflow, Modifiers::NONE, Key::Y);
    let after = description_in(&rig, &workflow);
    assert_eq!(after.len(), before.len() + 1, "{after}");
    assert_eq!(rig.app().session.permission_queue.len(), 1);
    assert_eq!(rig.app().session.input, "");
}

#[test]
fn memory_keys_work_in_its_window() {
    let memory = PaneId::Memory;
    let mut rig = rig_with_memories();
    assert_eq!(rig.app().memory_cursor, 0);
    rig.press_in(memory, Modifiers::NONE, Key::ArrowDown);
    rig.press_in(memory, Modifiers::NONE, Key::ArrowDown);
    assert_eq!(rig.app().memory_cursor, 2);
    rig.press_in(memory, Modifiers::NONE, Key::ArrowUp);
    assert_eq!(rig.app().memory_cursor, 1);
    assert!(!rig.app().show_memory, "the flag is for the docked tab");

    rig.type_text("draft");
    rig.press_in(memory, Modifiers::NONE, Key::Enter);
    rig.press_in(memory, Modifiers::NONE, Key::Delete);
    rig.press_in(memory, Modifiers::NONE, Key::ArrowUp);
    assert_eq!(rig.app().memory_cursor, 0);
    assert_eq!(rig.app().session.input, "draft");
    assert!(rig.app().session.messages.is_empty());
    assert!(rig.app().memory_view.is_none());
    assert!(rig.app().pending_memory_delete.is_none());

    // Without a draft both act on the memory, and ask in the main window.
    for _ in 0..5 {
        rig.press_with(Modifiers::NONE, Key::Backspace);
    }
    rig.times_raised(ViewportId::ROOT);
    rig.press_in(memory, Modifiers::NONE, Key::Delete);
    assert!(rig.app().pending_memory_delete.is_some());
    assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
    assert!(rig.windows.has_label(viewport_id(memory), WAITING));
    rig.press_with(Modifiers::NONE, Key::Escape);
    rig.press_in(memory, Modifiers::NONE, Key::Enter);
    assert!(rig.app().memory_view.is_some());
    assert!(!rig.app().show_memory);
}

#[test]
fn memory_keys_leave_the_menu_of_the_prompt_alone() {
    let mut rig = rig_with_memories();
    rig.type_text("/");
    let selected = |rig: &Rig| rig.app().slash_menu.as_ref().map(|menu| menu.selected);
    assert_eq!(selected(&rig), Some(0));
    rig.press_in(PaneId::Memory, Modifiers::NONE, Key::ArrowDown);
    assert_eq!(selected(&rig), Some(0));
}

#[test]
fn the_panes_have_their_own_keys_in_their_windows() {
    let mut rig = rig();
    rig.tear_off(PaneId::Diff);
    let layout = |rig: &Rig| rig.app().diff_pane.layout == DiffLayout::Split;
    let before = layout(&rig);
    rig.press_in(PaneId::Diff, Modifiers::NONE, Key::V);
    assert_eq!(layout(&rig), before, "the pane has no focus yet");
    rig.click_in(PaneId::Diff, MARK_REVIEWED);
    rig.press_in(PaneId::Diff, Modifiers::NONE, Key::V);
    assert_eq!(layout(&rig), !before);

    rig.open_flow();
    let workflow = rig.tear_off_workflow();
    let id = viewport_id(&workflow);
    let steps = steps_in(&rig, &workflow);
    rig.click_in(&workflow, ADD_AGENT);
    // Nothing of the main window takes them from it.
    rig.press_with(Modifiers::ALT, Key::S);
    rig.press_in(&workflow, CTRL, Key::Z);
    assert_eq!(steps_in(&rig, &workflow), steps);

    // The shifted chord pastes into a field there too.
    rig.windows.commands(id);
    rig.press_in(&workflow, CTRL | Modifiers::SHIFT, Key::V);
    let commands = rig.windows.commands(id);
    assert!(commands.contains(&ViewportCommand::RequestPaste));
    assert_eq!(rig.app().session.input, "");
}

#[test]
fn a_window_that_opens_again_starts_without_the_keyboard() {
    let mut rig = rig();
    let layout = |rig: &Rig| rig.app().diff_pane.layout == DiffLayout::Split;
    rig.tear_off(PaneId::Diff);
    rig.steps(20);
    rig.click_in(PaneId::Diff, MARK_REVIEWED);
    rig.close_window(PaneId::Diff);
    rig.tear_off(PaneId::Diff);
    let before = layout(&rig);
    rig.press_in(PaneId::Diff, Modifiers::NONE, Key::V);
    assert_eq!(layout(&rig), before);
}

#[test]
fn the_session_list_does_not_take_keys_of_a_panel_window() {
    let mut rig = rig();
    rig.tear_off(PaneId::Log);
    for _ in 0..2 {
        if !rig.app().sidebar.focused {
            rig.press_with(Modifiers::ALT, Key::S);
        }
    }
    assert!(rig.app().sidebar.focused);
    let session = rig.app().session.session_id.clone();
    rig.press_in(PaneId::Log, Modifiers::NONE, Key::ArrowDown);
    assert!(!rig.app().sidebar.focused);
    rig.press_in(PaneId::Log, Modifiers::NONE, Key::PageDown);
    rig.press_in(PaneId::Log, Modifiers::NONE, Key::Enter);
    assert_eq!(rig.app().session.session_id, session);
    assert!(rig.app().sidebar.visible);

    // Its shortcut goes there, also when the list had the keyboard before.
    for _ in 0..2 {
        rig.times_raised(ViewportId::ROOT);
        rig.press_in(PaneId::Log, Modifiers::ALT, Key::S);
        assert!(rig.app().sidebar.focused);
        assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
    }
}

// --------------------------------------------------------------------- raising

#[test]
fn a_shortcut_raises_the_window_every_time() {
    let mut rig = rig();
    let log = viewport_id(PaneId::Log);
    rig.tear_off(PaneId::Log);
    rig.press_with(Modifiers::ALT, Key::I);
    assert_eq!(rig.state_of(PaneId::Tasks), PanelState::Front);
    rig.times_raised(log);
    for _ in 0..2 {
        rig.press_with(Modifiers::ALT, Key::L);
        assert_eq!(rig.times_raised(log), 1);
        assert!(rig.app().show_tasks_panel);
        assert!(!rig.app().show_log);
        assert_eq!(rig.state_of(PaneId::Tasks), PanelState::Front);
    }
    // From another window, and with nothing in front in the left column.
    rig.press_with(Modifiers::ALT, Key::I);
    rig.tear_off(PaneId::Tasks);
    rig.times_raised(ViewportId::ROOT);
    rig.press_in(PaneId::Tasks, Modifiers::ALT, Key::L);
    assert_eq!(rig.times_raised(log), 1);
    assert_eq!(rig.times_raised(ViewportId::ROOT), 0);
    assert!(!rig.app().show_log);
    assert_eq!(rig.state_of(PaneId::Sessions), PanelState::Front);
}

#[test]
fn a_refused_focus_asks_for_attention() {
    for is_focused in [false, true] {
        let mut rig = rig();
        let log = viewport_id(PaneId::Log);
        rig.tear_off(PaneId::Log);
        rig.windows.set_focused(log, is_focused);
        rig.steps(1);
        rig.windows.commands(log);
        let asked = |rig: &Rig| {
            let wanted =
                ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational);
            let commands = rig.windows.commands(log);
            commands.into_iter().filter(|it| *it == wanted).count()
        };
        // Not with the harness's own key press, which takes several frames.
        let shortcut = press(Modifiers::ALT, Key::L);
        rig.harness.input_mut().events.push(shortcut);
        // A frame is a quarter of a second.
        rig.steps(2);
        assert_eq!(asked(&rig), 0, "it can still get the focus");
        rig.steps(10);
        assert_eq!(asked(&rig), usize::from(!is_focused));
    }
}

#[test]
fn alt_2_gives_the_main_tab_the_keyboard_beside_a_workflow_window() {
    let mut rig = rig();
    let workflow = rig.tear_off_workflow();
    let id = viewport_id(&workflow);
    rig.wait_for_list_in(&workflow);
    rig.press_in(&workflow, Modifiers::NONE, Key::Escape);
    assert!(!rig.windows.is_focused(id, NAME_LABEL));
    rig.times_raised(id);

    rig.press_with(Modifiers::ALT, Key::Num2);
    assert_eq!(rig.state_of(PaneId::Workflow), PanelState::Front);
    assert_eq!(rig.times_raised(id), 0);
    rig.wait_for_list();
    rig.type_text("flow");
    let name = (rig.harness).get_by_role_and_label(Role::TextInput, NAME_LABEL);
    assert_eq!(name.value().as_deref(), Some("flow"));
    assert_eq!(rig.app().session.input, "");
    let name = rig.windows.value(id, Role::TextInput, NAME_LABEL);
    assert_eq!(name.unwrap_or_default(), "");

    // What a command opens is in the tab as well.
    rig.open_flow();
    assert_eq!(rig.times_raised(id), 0);
    let steps = rig.harness.get_by_label(STEPS_LABEL);
    assert!(steps.is_focused());
    assert!(!rig.windows.has_label(id, STEPS_LABEL));
}

#[test]
fn a_workflow_that_comes_up_by_itself_takes_no_focus() {
    let attention = ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational);
    for is_focused in [false, true] {
        let mut rig = rig();
        let workflow = rig.tear_off_workflow();
        let id = viewport_id(&workflow);
        rig.windows.set_focused(id, is_focused);
        rig.steps(10);
        rig.windows.commands(id);
        rig.windows.commands(ViewportId::ROOT);

        rig.in_workflow(&workflow, |app| app.open_workflow_pane(None));
        rig.harness.ctx.request_repaint();
        rig.steps(10);
        let commands = rig.windows.commands(id);
        assert!(!commands.contains(&ViewportCommand::Focus), "{commands:?}");
        let minimized = ViewportCommand::Minimized(false);
        assert!(!commands.contains(&minimized), "{commands:?}");
        let asked = commands.iter().filter(|it| **it == attention).count();
        assert_eq!(asked, usize::from(!is_focused), "{commands:?}");
        assert_eq!(rig.times_raised(ViewportId::ROOT), 0);

        rig.in_workflow(&workflow, |app| {
            app.open_workflow_pane(None);
            app.workflow_pane.asked_for = true;
        });
        rig.harness.ctx.request_repaint();
        rig.steps(10);
        assert_eq!(rig.times_raised(id), 1, "a person asked for it");
    }
}

#[test]
fn a_workflow_that_comes_up_under_a_dialog_calls_for_nobody() {
    let mut rig = rig();
    let workflow = rig.tear_off_workflow();
    let id = viewport_id(&workflow);
    rig.windows.set_focused(id, false);
    rig.act(|app| app.show_shortcuts = true);
    rig.steps(10);
    rig.windows.commands(id);
    rig.windows.commands(ViewportId::ROOT);
    rig.in_workflow(&workflow, |app| app.open_workflow_pane(None));
    rig.harness.ctx.request_repaint();
    rig.steps(10);
    for window in [id, ViewportId::ROOT] {
        let commands = rig.windows.commands(window);
        assert!(!calls_for_a_person(&commands), "{commands:?}");
    }
}

#[test]
fn alt_1_in_a_panel_window_goes_to_the_transcript() {
    let mut rig = rig();
    rig.tear_off(PaneId::Log);
    rig.press_with(Modifiers::ALT, Key::Num2);
    assert_eq!(rig.state_of(PaneId::Workflow), PanelState::Front);
    assert!(!is_prompt_focused(&rig));
    rig.times_raised(ViewportId::ROOT);

    rig.press_in(PaneId::Log, Modifiers::ALT, Key::Num1);
    assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
    assert_eq!(rig.state_of(PaneId::Messages), PanelState::Front);
    assert!(is_prompt_focused(&rig));

    // The workflow is in the main window too.
    rig.press_in(PaneId::Log, Modifiers::ALT, Key::Num2);
    assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
    assert_eq!(rig.state_of(PaneId::Workflow), PanelState::Front);
}

#[test]
fn a_panel_turned_on_from_a_window_raises_the_main_one() {
    let mut rig = rig();
    rig.tear_off(PaneId::Log);
    rig.times_raised(ViewportId::ROOT);
    rig.press_in(PaneId::Log, Modifiers::ALT, Key::I);
    assert!(rig.app().show_tasks_panel);
    assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
    // Turning it off shows nothing.
    rig.press_in(PaneId::Log, Modifiers::ALT, Key::I);
    assert!(!rig.app().show_tasks_panel);
    assert_eq!(rig.times_raised(ViewportId::ROOT), 0);
}

#[test]
fn a_session_that_a_window_opens_raises_the_main_one() {
    let mut rig = rig();
    let log = viewport_id(PaneId::Log);
    rig.tear_off(PaneId::Log);
    for is_focused in [true, false] {
        rig.windows.set_focused(log, is_focused);
        rig.steps(1);
        rig.times_raised(ViewportId::ROOT);
        rig.act(|app| app.open_new_session().expect("a session"));
        rig.steps(3);
        // Asked for in the main window, it is there already.
        let wanted = usize::from(is_focused);
        assert_eq!(rig.times_raised(ViewportId::ROOT), wanted);
    }
}

// --------------------------------------------------------------------- dialogs

#[test]
fn a_dialog_dims_the_panel_windows() {
    let mut rig = rig();
    rig.open_flow();
    let workflow = rig.tear_off_workflow();
    let (log, id) = (viewport_id(PaneId::Log), viewport_id(&workflow));
    rig.tear_off(PaneId::Log);
    rig.times_raised(ViewportId::ROOT);
    let steps = steps_in(&rig, &workflow);

    rig.press_in(PaneId::Log, CTRL, Key::P);
    assert!(rig.app().palette.is_some());
    assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
    for window in [log, id] {
        assert!(rig.windows.has_label(window, WAITING));
    }

    rig.click_in(&workflow, ADD_AGENT);
    assert_eq!(steps_in(&rig, &workflow), steps);
    assert_eq!(rig.times_raised(ViewportId::ROOT), 1, "a press raises it");
    rig.press_in(&workflow, Modifiers::NONE, Key::Delete);
    rig.press_in(PaneId::Log, Modifiers::NONE, Key::Escape);
    rig.press_in(PaneId::Log, Modifiers::ALT, Key::Num1);
    assert!(rig.app().palette.is_some(), "it gets no key of a window");
    assert_eq!(steps_in(&rig, &workflow), steps);

    rig.press_with(Modifiers::NONE, Key::Escape);
    assert!(rig.app().palette.is_none());
    for window in [log, id] {
        assert!(!rig.windows.has_label(window, WAITING));
    }
    rig.click_in(&workflow, ADD_AGENT);
    assert_eq!(steps_in(&rig, &workflow), steps + 1);
}

#[test]
fn a_dialog_that_a_window_waited_for_raises_the_main_one() {
    let mut rig = rig();
    rig.tear_off(PaneId::Log);
    rig.times_raised(ViewportId::ROOT);
    rig.act(|app| app.show_shortcuts = true);
    rig.steps(3);
    assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
}

#[test]
fn only_some_dialogs_leave_the_panel_windows_alone() {
    let ctx = egui::Context::default();
    let blocks = |set: fn(&mut App)| {
        let mut app = support::make_app();
        set(&mut app);
        blocks_panel_windows(&ctx, &app)
    };
    assert!(!blocks(|_| ()));
    assert!(blocks(|app| app.show_shortcuts = true));
    assert!(blocks(|app| app.quit_confirm_open = true));
    assert!(blocks(App::open_sandbox_panel));
    // The queue pane draws these two.
    assert!(blocks(|app| app.queue_menu_open = true));
    assert!(blocks(|app| app.queue_show_open = true));
    assert!(!blocks(|app| {
        app.session.pending_rollback = Some(RollbackOfferState {
            session_id: "session".to_string(),
            status: "done".to_string(),
            iterations: 1,
            diffstat: String::new(),
            files: Vec::new(),
            ..RollbackOfferState::default()
        });
    }));
    // A question on top of one that leaves them alone.
    assert!(blocks(|app| {
        app.session.permission_queue.clear();
        app.db_prune_confirm_open = true;
    }));
    dialogs::about::open(&ctx);
    assert!(blocks(|_| ()), "an overlay of the window");
}

#[test]
fn a_second_press_in_one_frame_does_not_answer_the_dialog_of_the_first() {
    let mut rig = rig_with_memories();
    let id = viewport_id(PaneId::Memory);
    rig.windows.push(id, press(Modifiers::NONE, Key::Delete));
    rig.windows.push(id, press(Modifiers::NONE, Key::Enter));
    rig.steps(3);
    assert!(rig.app().pending_memory_delete.is_some());
    assert_eq!(rig.app().memory_cache_entries.len(), 3);
}

/// Whether a window was asked to come to the front, or asked for attention.
fn calls_for_a_person(commands: &[ViewportCommand]) -> bool {
    commands.iter().any(|command| {
        matches!(
            command,
            ViewportCommand::Focus | ViewportCommand::RequestUserAttention(_)
        )
    })
}

#[test]
fn quitting_asks_about_a_workflow_window_in_the_window_that_quits() {
    let mut rig = rig();
    rig.open_flow();
    let workflow = rig.tear_off_workflow();
    let id = viewport_id(&workflow);
    rig.click_in(&workflow, ADD_AGENT);
    // The person goes on in the main window.
    rig.windows.set_focused(id, false);
    rig.steps(10);
    rig.windows.commands(id);
    rig.times_raised(ViewportId::ROOT);

    rig.act(App::request_quit);
    // Longer than a window has to get the focus.
    rig.steps(10);
    let question = Some(ActiveDialog::QuitWorkflows);
    assert_eq!(dialogs::active(&rig.app()), question);
    assert!(rig.windows.has_label(id, WAITING));
    let commands = rig.windows.commands(id);
    assert!(!calls_for_a_person(&commands), "{commands:?}");
    // The person is there already.
    assert_eq!(rig.times_raised(ViewportId::ROOT), 0);
}

/// The plan of a research run is answered in the main window, whatever panel is in
/// a window of its own, and the keyboard is the prompt's again after that.
#[test]
fn a_research_plan_is_answered_while_a_panel_has_a_window() {
    for pane in [PaneId::Workflow, PaneId::Log] {
        let mut rig = rig();
        let id = if pane == PaneId::Workflow {
            rig.open_flow();
            viewport_id(rig.tear_off_workflow())
        } else {
            rig.tear_off(pane);
            viewport_id(pane)
        };
        rig.windows.set_focused(id, false);
        rig.steps(10);
        let prompt = prompt_id(&rig.harness.ctx);
        rig.harness.ctx.memory_mut(|m| m.request_focus(prompt));
        rig.steps(2);
        rig.type_text("abc");
        rig.windows.set_focused(id, true);
        rig.steps(2);
        rig.times_raised(ViewportId::ROOT);
        rig.act(|app| {
            app.research_plan = Some(Box::new(PendingPlan {
                project: "/project".to_string(),
                name: "runtimes".to_string(),
                topic: "rust async runtimes".to_string(),
                queries: "tokio".to_string(),
            }));
        });
        rig.steps(10);
        assert_eq!(rig.times_raised(ViewportId::ROOT), 1, "{pane:?}");
        assert!(rig.windows.has_label(id, WAITING), "{pane:?}");
        assert!(!is_prompt_focused(&rig), "{pane:?}");
        rig.windows.set_focused(id, false);
        rig.steps(1);

        rig.harness.get_by_label(START_RESEARCH).focus();
        rig.steps(1);
        rig.harness.key_press(Key::Enter);
        rig.steps(3);
        assert!(rig.app().research_plan.is_none(), "{pane:?}: answered");
        assert_eq!(rig.app().session.input, "abc", "{pane:?}: not sent");
        assert!(!rig.windows.has_label(id, WAITING), "{pane:?}");
        assert!(is_prompt_focused(&rig), "{pane:?}");
    }
}

/// Changes the description of the open workflow.
fn describe(app: &mut App, text: &str) {
    let edit = Edit::SetDescription(text.to_string());
    assert!(app.change_workflow(|document| document.edit(&edit, None)));
}

/// Does `work` on the workflow in its window while the person is in another
/// program, and expects that the question that it ends with calls for that window.
fn ask_after_work(work: fn(&mut App), is_wanted: fn(&Question) -> bool) {
    ask_after_work_with_focus(false, false, work, is_wanted);
}

/// As [`ask_after_work`]; with `has_focus` the person is still in the window when
/// the work starts, and leaves it before the next frame. With `opens_file` they have
/// asked for a file to be shown there, so the window comes to the front for it.
fn ask_after_work_with_focus(
    has_focus: bool,
    opens_file: bool,
    work: fn(&mut App),
    is_wanted: fn(&Question) -> bool,
) {
    let mut rig = rig();
    rig.write_workflow("other");
    rig.open_flow();
    let workflow = rig.tear_off_workflow();
    let id = viewport_id(&workflow);
    // A window that has lost the focus says so with its next frame. The work may
    // be done before that, so it starts after it.
    rig.windows.set_focused(id, has_focus);
    rig.steps(10);
    // What is done is adopted in a later frame.
    rig.in_workflow(&workflow, work);
    rig.harness.ctx.request_repaint();
    rig.windows.set_focused(id, false);
    rig.windows.commands(id);
    rig.windows.commands(ViewportId::ROOT);
    let asks = |app: &mut App| app.workflow_question().is_some();
    assert!(!rig.in_workflow(&workflow, asks));
    rig.step_until_in(&workflow, "it asks", asks);
    rig.steps(10);
    rig.in_workflow(&workflow, |app| {
        let question = app.workflow_question().expect("a question").question;
        assert!(is_wanted(question), "{question:?}");
    });
    // What came up later does not take the keyboard.
    let commands = rig.windows.commands(id);
    let attention = ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational);
    let asked = commands.iter().filter(|it| **it == attention).count();
    assert_eq!(asked, 1, "{commands:?}");
    let raised = commands.contains(&ViewportCommand::Focus);
    assert_eq!(raised, opens_file, "{commands:?}");
    assert!(rig.windows.title(id).ends_with(" (answer needed)"));
    let commands = rig.windows.commands(ViewportId::ROOT);
    assert!(!calls_for_a_person(&commands), "{commands:?}");
}

#[test]
fn the_question_before_a_run_calls_for_its_window() {
    ask_after_work(App::run_edited_workflow, |question| {
        matches!(question, Question::Start { .. })
    });
}

/// The work is done before the next frame, which still has the focus of the
/// window from the last one.
#[test]
fn a_question_that_is_there_at_once_calls_for_its_window_once() {
    let run = |app: &mut App| {
        app.run_edited_workflow();
        let deadline = Instant::now() + Duration::from_secs(30);
        // The next frame adopts the work only when its housekeeping is due.
        while !workflow_work_is_done_for_tests(app) || Instant::now() < app.housekeeping_due_at() {
            assert!(Instant::now() < deadline, "the work does not end");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    ask_after_work_with_focus(true, false, run, |question| {
        matches!(question, Question::Start { .. })
    });
}

#[test]
fn a_question_behind_a_permission_request_calls_for_its_window() {
    let run = |app: &mut App| {
        app.run_edited_workflow();
        app.session.permission_queue.push_back(permission_request());
    };
    ask_after_work(run, |question| matches!(question, Question::Start { .. }));
}

#[test]
fn the_question_about_a_changed_file_calls_for_its_window() {
    let save = |app: &mut App| {
        let file = app.cwd_path.join(".codemason/workflows/flow.json");
        let text = std::fs::read_to_string(&file).expect("file");
        std::fs::write(&file, text.replace("true", "false")).expect("write");
        describe(app, "ours");
        app.save_workflow();
    };
    ask_after_work(save, |question| {
        matches!(question, Question::Changed { .. })
    });
}

#[test]
fn the_question_after_a_save_calls_for_its_window() {
    let save_and_leave = |app: &mut App| {
        describe(app, "saved");
        app.save_workflow();
        app.edit_workflow("other".to_string());
        // Beside other workflows it comes to the front once the file is found.
        assert!(app.take_workflow_tab_request().is_none());
        describe(app, "typed since");
    };
    ask_after_work_with_focus(false, true, save_and_leave, |question| {
        matches!(question, Question::Unsaved(_))
    });
}

#[test]
fn a_dialog_takes_over_from_a_window_that_is_being_raised() {
    let mut rig = rig();
    let log = viewport_id(PaneId::Log);
    rig.tear_off(PaneId::Log);
    rig.windows.set_focused(log, false);
    rig.steps(10);
    let shortcut = press(Modifiers::ALT, Key::L);
    rig.harness.input_mut().events.push(shortcut);
    rig.steps(1);
    assert_eq!(rig.times_raised(log), 1);
    rig.times_raised(ViewportId::ROOT);

    rig.act(|app| app.show_shortcuts = true);
    rig.steps(10);
    assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
    let commands = rig.windows.commands(log);
    assert!(!calls_for_a_person(&commands), "{commands:?}");
}

#[test]
fn a_dialog_opened_by_a_button_in_a_window_has_the_keyboard() {
    // The editor of a memory, from the menu of its card.
    let mut rig = rig_with_memories();
    let id = viewport_id(PaneId::Memory);
    rig.windows.right_click(id, |label| label.contains("three"));
    rig.steps(3);
    rig.click_in(PaneId::Memory, EDIT);
    assert!(dialogs::memory_edit::is_open(&rig.harness.ctx));
    rig.press_with(CTRL, Key::End);
    rig.type_text(" more");
    let area = rig.harness.get_by_role_and_label(
        Role::MultilineTextInput,
        dialogs::memory_edit::CONTENT_LABEL,
    );
    assert!(area.is_focused());
    assert_eq!(area.value().as_deref(), Some("three more"));
    assert_eq!(rig.app().session.input, "");
}

#[test]
fn the_questions_of_the_main_tab_have_the_keyboard_beside_a_workflow_window() {
    let mut rig = rig();
    let file = rig.dir.path().join(".codemason/workflows/flow.json");
    let flow = serde_json::json!({
        "version": 1,
        "name": "flow",
        "inputs": { "goal": { "default": "calm" } },
        "steps": { "accept": { "type": "approval", "message": "Fine?" } },
    });
    std::fs::write(file, flow.to_string()).expect("write");
    rig.write_workflow("other");
    let window = rig.tear_off_workflow();
    rig.open_flow();

    // An input of the run, which is a field.
    rig.harness.get_by_role_and_label(Role::Button, RUN).click();
    rig.steps(3);
    rig.step_until("it asks", |app| app.workflow_question().is_some());
    rig.press_with(CTRL, Key::End);
    rig.type_text("er");
    {
        let app = rig.app();
        let question = app.workflow_question().expect("a question").question;
        let Question::Start { inputs, .. } = question else {
            panic!("{question:?}");
        };
        assert_eq!(inputs.get("goal").map(String::as_str), Some("calmer"));
    }
    rig.press_with(Modifiers::NONE, Key::Escape);
    assert!(rig.app().workflow_question().is_none());

    // The first button of a question without a field.
    rig.harness.get_by_label(ADD_AGENT).click();
    rig.steps(3);
    rig.act(|app| app.edit_workflow("other".to_string()));
    rig.step_until("it asks", |app| app.workflow_question().is_some());
    // The editor behind the question has one of the same name.
    let title = dialogs::workflow_editor::UNSAVED_TITLE;
    let dialog = rig.harness.get_by_role_and_label(Role::Dialog, title);
    let save = dialog.get_by_role_and_label(Role::Button, dialogs::workflow_editor::SAVE);
    assert!(save.is_focused());
    assert!(rig.windows.has_label(viewport_id(&window), WAITING));
    assert_eq!(rig.app().session.input, "");
}

#[test]
fn the_queue_menu_of_a_panel_window_opens_in_the_main_one() {
    let mut rig = rig();
    let log = viewport_id(PaneId::Log);
    rig.tear_off(PaneId::Log);
    rig.times_raised(ViewportId::ROOT);

    rig.press_in(PaneId::Log, Modifiers::ALT, Key::Q);
    assert!(rig.app().queue_menu_open);
    assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
    assert!(rig.windows.has_label(log, WAITING));

    rig.press_with(Modifiers::NONE, Key::Escape);
    assert!(!rig.app().queue_menu_open);
    assert!(!rig.windows.has_label(log, WAITING));
    rig.press_in(PaneId::Log, Modifiers::ALT, Key::I);
    assert!(rig.app().show_tasks_panel);
}

// ------------------------------------------------------------- the session list

const LIST: PaneId = PaneId::Sessions;

/// A rig with two sessions and the list in its own window.
fn rig_with_list() -> (Rig, [String; 2]) {
    let mut rig = rig();
    let ids = open_sessions(&mut rig, ["a", "b"]);
    rig.tear_off(LIST);
    rig.steps(3);
    assert_eq!(rig.windows.open(), [viewport_id(LIST)]);
    (rig, ids)
}

#[test]
fn keys_in_its_window_move_in_the_session_list() {
    let (mut rig, _) = rig_with_list();
    let before = rig.app().sidebar.cursor;
    rig.press_in(LIST, Modifiers::NONE, Key::ArrowDown);
    rig.press_in(LIST, Modifiers::NONE, Key::ArrowDown);
    assert_ne!(rig.app().sidebar.cursor, before);
    assert!(rig.app().sidebar.focused);

    // The filter takes text, and the prompt gets none of it.
    rig.press_in(LIST, Modifiers::NONE, Key::Slash);
    rig.type_in(LIST, "zz");
    assert!(rig.app().sidebar.filter_editing);
    assert_eq!(rig.app().session.input, "");
}

#[test]
fn typing_in_the_main_window_goes_to_the_prompt_again() {
    let (mut rig, _) = rig_with_list();
    rig.press_in(LIST, Modifiers::NONE, Key::ArrowDown);
    assert!(rig.app().sidebar.focused);
    rig.type_text("hello");
    assert!(!rig.app().sidebar.focused);
    assert_eq!(rig.app().session.input, "hello");
}

#[test]
fn a_session_chosen_in_the_list_window_opens_in_the_main_one() {
    let (mut rig, [first, last]) = rig_with_list();
    assert_eq!(selected(&rig), Some(last));
    let rows = build_rows(&rig.app());
    let is_first = |row: &SidebarRow| matches!(row, SidebarRow::Session { id, .. } if *id == first);
    let at = rows.iter().position(is_first).expect("its row");
    rig.app_mut().sidebar.cursor = at;
    rig.press_in(LIST, Modifiers::NONE, Key::Enter);
    rig.steps(5);
    assert_eq!(selected(&rig), Some(first));
    assert!(!rig.app().sidebar.focused, "the prompt has the keyboard");
    assert_eq!(rig.windows.open(), [viewport_id(LIST)]);
    assert!(rig.times_raised(ViewportId::ROOT) > 0);
}

#[test]
fn alt_s_raises_the_window_of_the_list_and_never_hides_it() {
    let (mut rig, _) = rig_with_list();
    let id = viewport_id(LIST);
    rig.times_raised(id);
    for _ in 0..3 {
        rig.press_with(Modifiers::ALT, Key::S);
        assert_eq!(rig.times_raised(id), 1);
        assert!(rig.app().sidebar.visible && rig.app().sidebar.focused);
        assert!(rig.is_docked(PaneId::Log), "the column stays");
    }
    rig.press_in(LIST, Modifiers::ALT, Key::S);
    assert!(rig.app().sidebar.visible);
    assert_eq!(rig.windows.open(), [id]);

    // The tab that has taken its place is turned on, and off when the list is back.
    assert_eq!(rig.state_of(PaneId::Context), PanelState::Front);
    assert!(rig.app().show_context_panel);
    rig.close_window(LIST);
    assert_eq!(rig.state_of(LIST), PanelState::Front);
    assert!(!rig.app().show_context_panel);
}

#[test]
fn the_menu_of_a_row_opens_in_the_window_of_the_list() {
    use codemason_gui::dialogs::session_menu::SESSION_MENU_TITLE;
    let (mut rig, _) = rig_with_list();
    let id = viewport_id(LIST);
    rig.windows
        .right_click(id, |label| label.contains("untitled"));
    rig.steps(3);
    assert!(rig.app().sidebar.menu.is_some());
    assert!(rig.windows.has_label(id, SESSION_MENU_TITLE));
    assert!(rig.harness.query_by_label(SESSION_MENU_TITLE).is_none());
    rig.press_in(LIST, Modifiers::NONE, Key::Escape);
    assert!(rig.app().sidebar.menu.is_none());

    // A press in the main window closes it too.
    rig.windows
        .right_click(id, |label| label.contains("untitled"));
    rig.steps(3);
    assert!(rig.app().sidebar.menu.is_some());
    rig.type_text("x");
    assert!(rig.app().sidebar.menu.is_none());
}
