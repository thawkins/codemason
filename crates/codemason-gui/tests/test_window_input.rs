//! Each window has its own keyboard and mouse input.

#[path = "support/mod.rs"]
mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use codemason_agent::message::{
    Message, MessagePart, Role as MessageRole, ToolCallState, ToolCallStatus,
};
use codemason_app_core::app::workflow_editor::{Next, Question};
use codemason_app_core::app::{App, PendingQuestion, PlanApprovalState, QuestionRequest};
use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::theme_tokens::ThemeCatalog;
use codemason_gui::Shell;
use codemason_gui::dialogs::confirm::QUIT_CANCEL;
use codemason_gui::dialogs::context_menu::CONTEXT_MENU_LABEL;
use codemason_gui::dialogs::{self, context_menu};
use codemason_gui::dock_tabs;
use codemason_gui::keys::default_keymap;
use codemason_gui::label_selection;
use codemason_gui::material::text_field::outlined_text_field;
use codemason_gui::page::{PageStyle, field_height, page_ui};
use codemason_gui::palette::{Palette, palette_for};
use codemason_gui::panel_windows::{forget_old_focus, frame_nr};
use codemason_gui::panels::messages::{
    COLLAPSE_ALL_LABEL, MessagesView, SCROLL_TO_BOTTOM_LABEL, is_scroll_requested,
    scroll_to_research,
};
use codemason_gui::panels::prompt::{
    ADD_FILES_LABEL, ATTACH_MENU_LABEL, PROMPT_LABEL, PromptInput, SLASH_LABEL, prompt_id,
    prompt_ui, prompt_visible_height,
};
use codemason_gui::panels::question_widget::{self, ANSWER_LABEL};
use codemason_gui::panels::queue::queue_ui;
use codemason_gui::panels::workflow_tab::{keyboard, workflow_tab_ui};
use codemason_gui::panels::{keyboard_owner, plan_widget};
use egui::{ViewportBuilder, ViewportId};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use support::windows::FakeWindows;

/// The id of the one window the tests open.
fn other_window() -> ViewportId {
    ViewportId::from_hash_of("test_other_window")
}

/// Draw `contents` in the other window.
fn show_other_window(ctx: &egui::Context, mut contents: impl FnMut(&mut egui::Ui)) {
    let builder = ViewportBuilder::default()
        .with_title("Other")
        .with_inner_size([400.0, 300.0]);
    ctx.show_viewport_immediate(other_window(), builder, |ui, _class| contents(ui));
}

#[test]
fn windows_are_drawn_apart() {
    /// Whether the window is shown, and what happened in it.
    struct State {
        is_shown: bool,
        clicks: usize,
        close_requests: usize,
        is_focused: bool,
    }
    let mut harness = Harness::builder().build_ui_state(
        |ui, state: &mut State| {
            ui.label("In the main window");
            if !state.is_shown {
                return;
            }
            let ctx = ui.ctx().clone();
            let clicks_before = state.clicks;
            show_other_window(&ctx, |ui| {
                if ui.button("In the window").clicked() {
                    state.clicks += 1;
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                }
                ui.label(format!("{} clicks", state.clicks));
                ui.input(|i| {
                    state.close_requests += usize::from(i.viewport().close_requested());
                    state.is_focused = i.focused;
                });
            });
            if state.clicks > clicks_before {
                ctx.send_viewport_cmd_to(other_window(), egui::ViewportCommand::Focus);
            }
        },
        State {
            is_shown: false,
            clicks: 0,
            close_requests: 0,
            is_focused: false,
        },
    );
    let windows = FakeWindows::install(&harness.ctx);
    harness.run();
    assert_eq!(windows.open(), [] as [ViewportId; 0]);

    harness.state_mut().is_shown = true;
    harness.run();
    let id = other_window();
    assert_eq!(windows.open(), [id]);
    assert_eq!(windows.title(id), "Other");
    assert!(windows.has_label(id, "In the window"));
    assert!(!windows.has_label(id, "In the main window"));
    assert!(harness.query_by_label("In the window").is_none());
    assert!(harness.query_by_label("In the main window").is_some());

    // The commands of both windows reach the window they were sent to.
    windows.commands(id);
    windows.click(id, "In the window");
    harness.run();
    assert_eq!(harness.state().clicks, 1);
    assert!(windows.has_label(id, "1 clicks"));
    let commands = windows.commands(id);
    assert!(commands.contains(&egui::ViewportCommand::Minimized(true)));
    assert!(commands.contains(&egui::ViewportCommand::Focus));
    assert_eq!(windows.commands(id), [] as [egui::ViewportCommand; 0]);
    harness
        .ctx
        .send_viewport_cmd_to(ViewportId::ROOT, egui::ViewportCommand::Focus);
    harness.run();
    assert!(
        windows
            .commands(ViewportId::ROOT)
            .contains(&egui::ViewportCommand::Focus)
    );

    assert!(harness.state().is_focused);
    windows.set_focused(id, false);
    windows.ask_to_close(id);
    harness.run_steps(3);
    assert!(!harness.state().is_focused);
    assert_eq!(harness.state().close_requests, 1);

    harness.state_mut().is_shown = false;
    harness.run();
    assert_eq!(windows.open(), [] as [ViewportId; 0]);
}

#[test]
fn a_control_in_one_window_does_not_hide_the_others_record() {
    /// Whether the other window is shown, and what each window was told when
    /// its frame began.
    #[derive(Default)]
    struct State {
        is_shown: bool,
        main_holds: bool,
        other_holds: bool,
    }
    /// Draw a control that has the focus and acts from the keyboard.
    fn focused_control(ui: &mut egui::Ui) {
        let button = ui.button("Control");
        button.request_focus();
        keyboard_owner::register(ui.ctx(), button.id);
    }
    let mut harness = Harness::builder().build_ui_state(
        |ui, state: &mut State| {
            state.main_holds = keyboard_owner::holds_keyboard(ui.ctx());
            focused_control(ui);
            if state.is_shown {
                show_other_window(ui.ctx(), |ui| {
                    state.other_holds = keyboard_owner::holds_keyboard(ui.ctx());
                    // Another id than in the main window.
                    ui.push_id("other", focused_control);
                });
            }
        },
        State::default(),
    );
    let _windows = FakeWindows::install(&harness.ctx);
    // The frames are counted per window, so the counts differ from now on.
    harness.run_steps(20);
    assert!(harness.state().main_holds);

    harness.state_mut().is_shown = true;
    for _ in 0..3 {
        harness.step();
        assert!(harness.state().main_holds);
    }
    assert!(harness.state().other_holds);
}

/// Where the main window has its tab strip or its transcript.
const AREA: egui::Rect = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(300.0, 30.0));

/// A point of [`AREA`].
const INSIDE: egui::Pos2 = egui::pos2(50.0, 15.0);

/// The events of a click with `button` at [`INSIDE`].
fn click_inside(button: egui::PointerButton) -> Vec<egui::Event> {
    let press = |pressed| egui::Event::PointerButton {
        pos: INSIDE,
        button,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    vec![egui::Event::PointerMoved(INSIDE), press(true), press(false)]
}

/// The right-clicks that a label at [`AREA`] got in each window.
#[derive(Default)]
struct RightClicks {
    main: usize,
    other: usize,
}

/// Two windows with a label at [`AREA`]; `record` runs in every frame of the
/// main window.
fn two_labels(record: fn(&egui::Ui)) -> (Harness<'static, RightClicks>, FakeWindows) {
    fn is_right_clicked(ui: &mut egui::Ui) -> bool {
        let label = egui::Label::new("Label").sense(egui::Sense::click());
        ui.put(AREA, label).secondary_clicked()
    }
    let mut harness = Harness::builder().build_ui_state(
        move |ui, clicks: &mut RightClicks| {
            record(ui);
            clicks.main += usize::from(is_right_clicked(ui));
            show_other_window(ui.ctx(), |ui| {
                clicks.other += usize::from(is_right_clicked(ui));
            });
        },
        RightClicks::default(),
    );
    let windows = FakeWindows::install(&harness.ctx);
    harness.run();
    (harness, windows)
}

/// Right-click in the other window, which must reach its label.
fn right_click_other(harness: &mut Harness<'_, RightClicks>, windows: &FakeWindows) {
    for event in click_inside(egui::PointerButton::Secondary) {
        windows.push(other_window(), event);
    }
    harness.run();
    assert_eq!(harness.state().other, 1, "the other window gets its click");
    assert_eq!(harness.state().main, 0);
}

/// Right-click in the main window.
fn right_click_main(harness: &mut Harness<'_, RightClicks>) {
    for event in click_inside(egui::PointerButton::Secondary) {
        harness.event(event);
    }
    harness.run();
}

#[test]
fn a_right_click_in_another_window_is_not_taken() {
    // The tab strip of the main window.
    let (mut harness, windows) = two_labels(|ui| {
        dock_tabs::install(ui.ctx());
        dock_tabs::set_strip(ui.ctx(), ui.layer_id(), AREA);
    });
    right_click_other(&mut harness, &windows);
    right_click_main(&mut harness);
    assert_eq!(harness.state().main, 0, "the strip has no menu");

    // The transcript of the main window.
    let (mut harness, windows) = two_labels(|ui| {
        context_menu::install(ui.ctx());
        context_menu::set_transcript_area(ui.ctx(), ui.layer_id(), AREA);
    });
    right_click_other(&mut harness, &windows);
    assert!(!context_menu::take_transcript_right_click(&harness.ctx));
    right_click_main(&mut harness);
    assert_eq!(harness.state().main, 0, "the transcript opens its own menu");
    assert!(context_menu::take_transcript_right_click(&harness.ctx));
}

#[test]
fn a_press_in_another_window_keeps_the_transcripts_text() {
    let mut harness = Harness::builder().build_ui(|ui| {
        context_menu::install(ui.ctx());
        ui.label("Transcript");
        show_other_window(ui.ctx(), |ui| {
            ui.label("Other");
        });
    });
    let windows = FakeWindows::install(&harness.ctx);
    harness.run();
    let text = harness.get_by_label("Transcript").rect();
    for event in drag(text.left_center(), text.right_center()) {
        harness.event(event);
    }
    harness.run();
    let selected = context_menu::selected_transcript_text(&harness.ctx);
    assert_eq!(selected.as_deref(), Some("Transcript"));

    for event in click_inside(egui::PointerButton::Primary) {
        windows.push(other_window(), event);
    }
    harness.step();
    let selected = context_menu::selected_transcript_text(&harness.ctx);
    assert_eq!(selected.as_deref(), Some("Transcript"));
}

/// The events of a drag with the primary button.
fn drag(from: egui::Pos2, to: egui::Pos2) -> [egui::Event; 4] {
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    [
        egui::Event::PointerMoved(from),
        button(from, true),
        egui::Event::PointerMoved(to),
        button(to, false),
    ]
}

/// What the other window says while it has a selection itself.
const HAS_SELECTION: &str = "This window has a selection";

/// Show the other window with a label in its top left corner.
fn show_other_text(ctx: &egui::Context) {
    show_other_window(ctx, |ui| {
        let is_selected = label_selection::has_selection(ui.ctx());
        ui.label("Text of the other window");
        if is_selected {
            ui.label(HAS_SELECTION);
        }
    });
}

/// Select a part of the label of [`show_other_text`].
fn select_in_other_window<S>(harness: &mut Harness<'_, S>, windows: &FakeWindows) {
    for event in drag(egui::pos2(2.0, 8.0), egui::pos2(60.0, 8.0)) {
        windows.push(other_window(), event);
        harness.step();
    }
    harness.run();
    assert!(windows.has_label(other_window(), HAS_SELECTION));
}

/// A main window with a text field, and whether the other window is shown.
struct Field {
    text: String,
    is_shown: bool,
}

/// Select a part of the text field in the main window.
fn select_in_field(harness: &mut Harness<'_, Field>) {
    let field = harness.get_by_role(egui::accesskit::Role::TextInput).rect();
    let from = field.left_center() + egui::vec2(6.0, 0.0);
    for event in drag(from, from + egui::vec2(60.0, 0.0)) {
        harness.event(event);
    }
    harness.run();
}

/// A main window with a text field, and the other window with a text that is
/// selected.
fn field_and_other_selection() -> (Harness<'static, Field>, FakeWindows) {
    let mut harness = Harness::builder().build_ui_state(
        |ui, state: &mut Field| {
            context_menu::install(ui.ctx());
            let name = ui.label("Draft").id;
            ui.text_edit_singleline(&mut state.text).labelled_by(name);
            if state.is_shown {
                show_other_text(ui.ctx());
            }
        },
        Field {
            text: "a draft in the prompt".to_string(),
            is_shown: true,
        },
    );
    let windows = FakeWindows::install(&harness.ctx);
    harness.run();
    select_in_other_window(&mut harness, &windows);
    (harness, windows)
}

#[test]
fn a_selection_in_another_window_does_not_make_the_draft_transcript_text() {
    let (mut harness, _windows) = field_and_other_selection();
    select_in_field(&mut harness);
    assert_eq!(context_menu::selected_transcript_text(&harness.ctx), None);
}

#[test]
fn a_selection_in_a_closed_window_does_not_make_the_draft_transcript_text() {
    let (mut harness, windows) = field_and_other_selection();
    harness.state_mut().is_shown = false;
    harness.run();
    assert_eq!(windows.open(), [] as [ViewportId; 0]);
    select_in_field(&mut harness);
    assert_eq!(context_menu::selected_transcript_text(&harness.ctx), None);
}

/// The whole main window with a message and a running turn, beside the other
/// window.
struct ShellRig {
    harness: Harness<'static, Shell>,
    windows: FakeWindows,
    /// Set when the turn is asked to stop.
    cancel: Arc<AtomicBool>,
    /// The shell runs the App's async code on it.
    _runtime: tokio::runtime::Runtime,
}

impl ShellRig {
    fn new() -> Self {
        let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
        let cancel = Arc::new(AtomicBool::new(false));
        let app = {
            let _enter = runtime.enter();
            let mut app = support::make_app();
            app.session.session_id = Some("session".to_string());
            app.session.messages = vec![Message::user_text("session", "In the transcript")];
            app.session.is_processing = true;
            app.session.cancel_flag = Some(Arc::clone(&cancel));
            app
        };
        let (_events, events) = tokio::sync::mpsc::unbounded_channel();
        let (_logs, logs) = tui_log_channel(16);
        let shell = Shell::new(app)
            .with_keymap(default_keymap(craft_keymap::Platform::Linux))
            .with_sources(events, logs, runtime.handle().clone());
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1200.0, 900.0))
            .build_ui_state(
                |ui, shell: &mut Shell| {
                    shell.update(ui);
                    show_other_text(ui.ctx());
                },
                shell,
            );
        let windows = FakeWindows::install(&harness.ctx);
        harness.run();
        Self {
            harness,
            windows,
            cancel,
            _runtime: runtime,
        }
    }

    /// Press Ctrl+C or Ctrl+X in the main window, as egui-winit reports it.
    fn ctrl(&mut self, event: egui::Event) {
        let ctrl = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
        let events = &mut self.harness.input_mut().events;
        events.extend([egui::Event::ModifiersChanged(ctrl), event]);
        self.harness.run();
        let events = &mut self.harness.input_mut().events;
        events.push(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
        self.harness.run();
    }

    /// Whether Ctrl+X, then Ctrl+C reached the App.
    fn cut_and_copy_reach_app(&mut self) -> (bool, bool) {
        self.ctrl(egui::Event::Cut);
        let has_cancelled = self.cancel.load(Ordering::Relaxed);
        self.ctrl(egui::Event::Copy);
        (has_cancelled, self.harness.state().app().quit_armed)
    }
}

#[test]
fn a_selection_in_another_window_leaves_ctrl_c_and_ctrl_x_to_the_app() {
    let mut rig = ShellRig::new();
    select_in_other_window(&mut rig.harness, &rig.windows);
    assert_eq!(rig.cut_and_copy_reach_app(), (true, true));
}

#[test]
fn a_selection_in_each_window_counts_for_its_own() {
    let mut rig = ShellRig::new();
    let text = rig.harness.get_by_label("In the transcript").rect();
    let inset = egui::vec2(1.0, 0.0);
    for event in drag(text.left_center() + inset, text.right_center() - inset) {
        rig.harness.event(event);
    }
    rig.harness.run();
    select_in_other_window(&mut rig.harness, &rig.windows);
    let selected = context_menu::selected_transcript_text(&rig.harness.ctx);
    assert_eq!(selected.as_deref(), Some("In the transcript"));
    assert_eq!(rig.cut_and_copy_reach_app(), (false, false));

    // The one of the main window ends; that of the other window stays.
    rig.harness.get_by_label(PROMPT_LABEL).click();
    rig.harness.run();
    assert!(rig.windows.has_label(other_window(), HAS_SELECTION));
    assert_eq!(rig.cut_and_copy_reach_app(), (true, true));
}

/// The Workflow tab in the main window and in the other one, which is drawn first.
struct TwoTabs {
    app: App,
    palette: Palette,
    /// Whether the other window is open.
    is_open: bool,
    /// Whether the main window shows the tab, and not what covers it.
    is_in_main: bool,
    /// What the main window does in its next frame.
    call: Option<fn(&egui::Context, &mut App)>,
    /// What the other window does in its next frame.
    other_call: Option<fn(&egui::Context, &mut App)>,
    /// What had the focus at the end of the frame of each window.
    main_focus: Option<egui::Id>,
    other_focus: Option<egui::Id>,
}

/// [`TwoTabs`] with the tab in both windows.
fn two_tabs() -> (Harness<'static, TwoTabs>, FakeWindows) {
    let mut harness = Harness::builder().build_ui_state(
        |ui, state: &mut TwoTabs| {
            let ctx = ui.ctx().clone();
            if let Some(call) = state.call.take() {
                call(&ctx, &mut state.app);
            }
            if state.is_open {
                let mut call = state.other_call.take();
                show_other_window(&ctx, |ui| {
                    forget_old_focus(ui.ctx());
                    if let Some(call) = call.take() {
                        call(ui.ctx(), &mut state.app);
                    }
                    workflow_tab_ui(ui, &mut state.app, &state.palette);
                    keyboard::hold(ui, &state.app);
                    state.other_focus = ui.memory(|m| m.focused());
                });
            }
            if state.is_in_main {
                workflow_tab_ui(ui, &mut state.app, &state.palette);
            }
            keyboard::hold(ui, &state.app);
            state.main_focus = ui.memory(|m| m.focused());
        },
        TwoTabs {
            app: support::make_app(),
            palette: Palette::from_tokens(
                &ThemeCatalog::builtin()
                    .get("document-light")
                    .expect("built-in"),
            ),
            is_open: false,
            is_in_main: true,
            call: None,
            other_call: None,
            main_focus: None,
            other_focus: None,
        },
    );
    let windows = FakeWindows::install(&harness.ctx);
    harness.state_mut().is_open = true;
    harness.run_steps(5);
    assert_eq!(windows.open(), [other_window()]);
    (harness, windows)
}

/// What has the focus in the main window, and in the other one.
fn focus(harness: &Harness<'_, TwoTabs>) -> (Option<egui::Id>, Option<egui::Id>) {
    let state = harness.state();
    (state.main_focus, state.other_focus)
}

#[test]
fn the_keyboard_of_the_workflow_belongs_to_one_window() {
    let (mut harness, _windows) = two_tabs();
    assert_eq!(focus(&harness), (None, None));

    // The tab of the window that asks gets the keyboard, and keeps it.
    harness.state_mut().call = Some(keyboard::request);
    for frame in 0..8 {
        harness.step();
        assert_eq!(focus(&harness).1, None, "frame {frame}");
    }
    let tab = focus(&harness).0;
    assert!(tab.is_some());

    // What is held back in the one window is not held back in the other.
    harness.state_mut().is_in_main = false;
    harness.state_mut().call = Some(|ctx, app| keyboard::give_up_unless_typing(ctx, app, true));
    for frame in 0..8 {
        harness.step();
        assert_eq!(focus(&harness).1, None, "frame {frame}");
    }
    let held = focus(&harness).0;
    assert!(held.is_some() && held != tab, "{held:?}");
}

#[test]
fn taking_and_giving_up_the_keyboard_act_on_one_window() {
    let (mut harness, _windows) = two_tabs();
    harness.state_mut().other_call = Some(keyboard::take);
    for frame in 0..8 {
        harness.step();
        assert_eq!(focus(&harness).0, None, "frame {frame}");
    }
    let tab = focus(&harness).1;
    assert!(tab.is_some());

    harness.state_mut().call = Some(keyboard::take);
    harness.run_steps(8);
    assert_eq!(focus(&harness), (tab, tab));

    // There is no prompt here, so nothing has the focus of the main window.
    harness.state_mut().call = Some(keyboard::give_up);
    harness.run_steps(8);
    assert_eq!(focus(&harness), (None, tab));
}

#[test]
fn a_window_that_opens_again_does_not_have_the_keyboard_it_had() {
    let (mut harness, windows) = two_tabs();
    harness.run_steps(20);
    harness.state_mut().other_call = Some(keyboard::take);
    harness.run_steps(8);
    assert!(focus(&harness).1.is_some());

    harness.state_mut().is_open = false;
    harness.run_steps(5);
    assert_eq!(windows.open(), [] as [ViewportId; 0]);
    harness.state_mut().is_open = true;
    for frame in 0..8 {
        harness.step();
        assert_eq!(focus(&harness).1, None, "frame {frame}");
    }
}

#[test]
fn the_frame_count_of_a_window_goes_on_when_it_is_opened_again() {
    let mut harness = Harness::builder().build_ui_state(
        |ui, (is_shown, count): &mut (bool, u64)| {
            if *is_shown {
                show_other_window(ui.ctx(), |ui| {
                    forget_old_focus(ui.ctx());
                    *count = frame_nr(ui.ctx());
                });
            }
        },
        // The harness has drawn some frames before the windows are apart.
        (false, 0),
    );
    let _windows = FakeWindows::install(&harness.ctx);
    for frames in [1, 20, 1, 3] {
        harness.state_mut().0 = false;
        harness.run_steps(2);
        let last = harness.state().1;
        harness.state_mut().0 = true;
        harness.run_steps(1);
        // What was recorded in the frame before can still be good.
        let first = harness.state().1;
        assert!(first > last + 1, "{last} then {first}");
        harness.run_steps(frames);
        assert_eq!(harness.state().1, first + frames as u64);
    }
}

// ------------------------------------- a session with its prompt in each window

/// The size of both windows with a session.
const SESSION_WINDOW: egui::Vec2 = egui::Vec2::new(800.0, 700.0);

/// How much of a window is below its transcript, for the prompt.
const PROMPT_ROOM: f32 = 260.0;

/// A window with the transcript and the prompt of a session.
struct SessionPane {
    app: App,
    view: MessagesView,
    input: PromptInput,
    /// What the window does at the end of its next frame.
    call: Option<fn(&egui::Context, &mut App)>,
    /// Whether the window draws the dialogs, which the shell does last.
    has_dialogs: bool,
    /// The height of the editor and of the prompt field, as they are known
    /// before the frame draws them, which is when the shell reads them.
    heights: (Option<f32>, Option<f32>),
    /// The question whose control has the keyboard, and whether a button of a
    /// plan has it, as they are known when the frame begins.
    question: Option<String>,
    has_plan_button: bool,
    /// Whether the prompt had the keyboard when the frame ended.
    has_prompt: bool,
    /// The right-clicks on the transcript.
    right_clicks: usize,
}

impl SessionPane {
    /// The session `id`, with `messages`.
    fn new(id: &str, messages: Vec<Message>) -> Self {
        let mut app = support::make_app();
        app.session.session_id = Some(id.to_string());
        app.session.messages = messages;
        Self {
            app,
            view: MessagesView::default(),
            input: PromptInput::default(),
            call: None,
            has_dialogs: false,
            heights: (None, None),
            question: None,
            has_plan_button: false,
            has_prompt: false,
            right_clicks: 0,
        }
    }

    /// Draw it as the shell draws the transcript and the prompt.
    fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        context_menu::install(&ctx);
        self.heights = (prompt_visible_height(&ctx), field_height(&ctx));
        self.question = question_widget::holds_keyboard(&ctx);
        self.has_plan_button = plan_widget::holds_keyboard(&ctx);
        self.input.prepare(&ctx, &mut self.app);
        let palette = palette_for(&self.app, &ctx);
        let area = ui.max_rect();
        let (page, field) = area.split_top_bottom_at_y(area.bottom() - PROMPT_ROOM);
        let (app, view) = (&mut self.app, &mut self.view);
        ui.scope_builder(egui::UiBuilder::new().max_rect(page), |ui| {
            page_ui(ui, &palette, PageStyle::Page, |ui| {
                let shown = view.show(ui, app, &palette);
                view.apply_actions(ui.ctx(), app);
                context_menu::set_transcript_area(ui.ctx(), shown.layer_id, shown.interact_rect);
            });
        });
        self.right_clicks += usize::from(context_menu::take_transcript_right_click(&ctx));
        ui.scope_builder(egui::UiBuilder::new().max_rect(field), |ui| {
            page_ui(ui, &palette, PageStyle::Field, |ui| {
                queue_ui(ui, app);
                prompt_ui(ui, app);
            });
        });
        if let Some(call) = self.call.take() {
            call(&ctx, &mut self.app);
        }
        if self.has_dialogs {
            dialogs::show(&ctx, &mut self.app);
        }
        self.has_prompt = ctx.text_edit_focused();
    }

    /// Whether the transcript is at its first message.
    fn is_at_start(&self) -> bool {
        self.view.first_visible_id() == Some(self.app.session.messages[0].id.as_str())
    }
}

/// The session of the main window, and that of the other one, which is drawn
/// after it.
struct TwoSessions {
    main: SessionPane,
    other: SessionPane,
    /// Whether the other window is open. Not before the windows are apart: the
    /// harness draws some frames when it is built.
    is_open: bool,
}

/// `main` and `other` in a window each.
fn two_sessions(
    main: SessionPane,
    other: SessionPane,
) -> (Harness<'static, TwoSessions>, FakeWindows) {
    let mut harness = Harness::builder()
        .with_size(SESSION_WINDOW)
        .with_max_steps(64)
        .build_ui_state(
            |ui, state: &mut TwoSessions| {
                state.main.draw(ui);
                if !state.is_open {
                    return;
                }
                let builder = ViewportBuilder::default().with_inner_size(SESSION_WINDOW);
                ui.ctx()
                    .show_viewport_immediate(other_window(), builder, |ui, _class| {
                        state.other.draw(ui);
                    });
            },
            TwoSessions {
                main,
                other,
                is_open: false,
            },
        );
    let windows = FakeWindows::install(&harness.ctx);
    harness.state_mut().is_open = true;
    harness.run();
    (harness, windows)
}

/// `count` messages of the session `id`.
fn many_messages(id: &str, count: usize) -> Vec<Message> {
    (0..count)
        .map(|i| Message::user_text(id, format!("message {i} of {id}")))
        .collect()
}

/// A window with an empty session.
fn empty_pane(id: &str) -> SessionPane {
    SessionPane::new(id, Vec::new())
}

/// The events that turn the wheel at `pos`; `points` below 0 go down.
fn wheel(pos: egui::Pos2, points: f32) -> [egui::Event; 2] {
    [
        egui::Event::PointerMoved(pos),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, points),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

/// The events of `key`, whose modifiers are released with it.
fn key_press(key: egui::Key, modifiers: egui::Modifiers) -> [egui::Event; 2] {
    [true, false].map(|pressed| egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: if pressed {
            modifiers
        } else {
            egui::Modifiers::NONE
        },
    })
}

/// Do `events` in the main window, or in the other one.
fn send<S>(
    harness: &mut Harness<'_, S>,
    windows: &FakeWindows,
    in_main: bool,
    events: impl IntoIterator<Item = egui::Event>,
) {
    for event in events {
        if in_main {
            harness.event(event);
        } else {
            windows.push(other_window(), event);
        }
    }
    harness.run();
}

#[test]
fn each_prompt_has_its_cursor_and_height() {
    let mut main = empty_pane("main");
    main.app.session.input = "one line".to_string();
    main.app.session.input_cursor = 8;
    let mut other = empty_pane("other");
    other.app.session.input = "1\n2\n3\n4\n5".to_string();
    other.app.session.input_cursor = 2;
    let (mut harness, windows) = two_sessions(main, other);

    let (low, high) = heights(&harness);
    assert!(low.0 * 2.0 < high.0, "the editors: {low:?} {high:?}");
    assert!(low.1 + 20.0 < high.1, "the fields: {low:?} {high:?}");

    // Selected in the one prompt, and typed over after frames of the other.
    harness.get_by_label(PROMPT_LABEL).click();
    harness.run();
    let ctrl = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
    send(&mut harness, &windows, true, key_press(egui::Key::A, ctrl));
    windows.click(other_window(), PROMPT_LABEL);
    harness.run_steps(3);
    let cursor = harness.state().other.app.session.input_cursor;
    let typed = [egui::Event::Text("x".to_string())];
    send(&mut harness, &windows, true, typed);
    let state = harness.state();
    assert_eq!(state.main.app.session.input, "x");
    assert_eq!(state.main.app.session.input_cursor, 1);
    assert_eq!(state.other.app.session.input, "1\n2\n3\n4\n5");
    assert_eq!(state.other.app.session.input_cursor, cursor);
}

/// The heights of the editor and the field in each window.
#[track_caller]
fn heights(harness: &Harness<'_, TwoSessions>) -> ((f32, f32), (f32, f32)) {
    let known = |pane: &SessionPane| {
        let (editor, field) = pane.heights;
        (editor.expect("drawn"), field.expect("drawn"))
    };
    let state = harness.state();
    (known(&state.main), known(&state.other))
}

#[test]
fn jump_to_end_moves_one_transcript() {
    let pane = |id| SessionPane::new(id, many_messages(id, 80));
    let (mut harness, windows) = two_sessions(pane("main"), pane("other"));
    let to_start = || wheel(egui::pos2(300.0, 200.0), 100_000.0);
    let at_start = |harness: &Harness<'_, TwoSessions>| {
        let state = harness.state();
        (state.main.is_at_start(), state.other.is_at_start())
    };
    assert_eq!(at_start(&harness), (false, false));
    send(&mut harness, &windows, true, to_start());
    send(&mut harness, &windows, false, to_start());
    assert_eq!(at_start(&harness), (true, true));

    windows.click(other_window(), SCROLL_TO_BOTTOM_LABEL);
    harness.run();
    assert_eq!(at_start(&harness), (true, false));

    send(&mut harness, &windows, false, to_start());
    harness.get_by_label(SCROLL_TO_BOTTOM_LABEL).click();
    harness.run();
    assert_eq!(at_start(&harness), (false, true));
}

#[test]
fn a_jump_to_a_research_card_waits_for_its_own_window() {
    let (mut harness, _windows) = two_sessions(empty_pane("main"), empty_pane("other"));
    // The main window is drawn first, so it would take the request.
    harness.state_mut().other.call = Some(|ctx, _| {
        scroll_to_research(ctx, "run");
        assert!(is_scroll_requested(ctx));
        assert!(!requested_in_main(ctx));
    });
    harness.step();
    assert!(!is_scroll_requested(&harness.ctx));
}

/// Whether the main window was asked to go somewhere, seen from another one.
fn requested_in_main(ctx: &egui::Context) -> bool {
    // The ids of the main window are those that every window had before.
    let id = egui::Id::unique("transcript_scroll_to_research");
    ctx.data(|d| d.get_temp::<String>(id)).is_some()
}

#[test]
fn the_attach_menu_opens_in_one_window() {
    let (mut harness, windows) = two_sessions(empty_pane("main"), empty_pane("other"));
    let is_open = |harness: &Harness<'_, TwoSessions>| {
        let in_main = harness.query_by_label(ADD_FILES_LABEL).is_some();
        (in_main, windows.has_label(other_window(), ADD_FILES_LABEL))
    };
    windows.click(other_window(), ATTACH_MENU_LABEL);
    harness.run();
    assert_eq!(is_open(&harness), (false, true));

    // Escape in the main window is not for the menu of the other one.
    let escape = || key_press(egui::Key::Escape, egui::Modifiers::NONE);
    send(&mut harness, &windows, true, escape());
    assert_eq!(is_open(&harness), (false, true));
    send(&mut harness, &windows, false, escape());
    assert_eq!(is_open(&harness), (false, false));

    harness.get_by_label(ATTACH_MENU_LABEL).click();
    harness.run();
    assert_eq!(is_open(&harness), (true, false));
}

/// A reply that ran a command, which is folded into a row.
fn command_reply() -> Message {
    let state = ToolCallState {
        status: ToolCallStatus::Completed,
        input: serde_json::json!({ "command": "ls" }),
        output: None,
        error: None,
        duration_ms: Some(10),
    };
    let call = MessagePart::ToolCall {
        tool: "Bash".to_string(),
        call_id: "call".to_string(),
        state: Box::new(state),
    };
    Message::new("session", MessageRole::Assistant, vec![call])
}

#[test]
fn collapse_all_acts_on_one_window() {
    const ROW: &str = "Ran 1 command";
    const INSIDE_ROW: &str = "Bash: completed";
    // The same message, so that nothing but the window tells the rows apart.
    let message = command_reply();
    let pane = |id| SessionPane::new(id, vec![message.clone()]);
    let (mut harness, windows) = two_sessions(pane("main"), pane("other"));
    let is_open = |harness: &Harness<'_, TwoSessions>| {
        let main = harness.query_by_label_contains(INSIDE_ROW).is_some();
        (main, windows.has_label_with(other_window(), INSIDE_ROW))
    };
    assert_eq!(is_open(&harness), (false, false));
    harness.get_by_label(ROW).click();
    harness.run();
    assert_eq!(
        is_open(&harness),
        (true, false),
        "a row opens in one window"
    );
    windows.click(other_window(), ROW);
    harness.run();
    assert_eq!(is_open(&harness), (true, true));

    windows.click(other_window(), COLLAPSE_ALL_LABEL);
    harness.run();
    assert_eq!(is_open(&harness), (true, false));
    windows.click(other_window(), ROW);
    harness.run();
    harness.get_by_label(COLLAPSE_ALL_LABEL).click();
    harness.run();
    assert_eq!(is_open(&harness), (false, true));
}

/// A session with the question `question` that is answered with text.
fn asking_pane(id: &str) -> SessionPane {
    let mut pane = empty_pane(id);
    pane.app
        .session
        .questions
        .push(PendingQuestion::new(QuestionRequest {
            id: format!("question of {id}"),
            session_id: id.to_string(),
            question: "What name?".to_string(),
            options: Vec::new(),
            default_index: None,
            expire_at_ms: None,
            secret: false,
        }));
    pane
}

/// The answer that a person has begun to write in the session `id`.
fn draft(harness: &Harness<'_, TwoSessions>, id: &str) -> Option<String> {
    let question = format!("question of {id}");
    question_widget::held_state_for_test(&harness.ctx, id, &question).0
}

#[test]
fn a_half_written_answer_survives_a_frame_of_another_session() {
    let (mut harness, windows) = two_sessions(asking_pane("main"), asking_pane("other"));
    harness.get_by_label(ANSWER_LABEL).click();
    harness.run();
    let typed = |text: &str| [egui::Event::Text(text.to_string())];
    send(&mut harness, &windows, true, typed("half an"));
    windows.click(other_window(), ANSWER_LABEL);
    harness.run();
    send(&mut harness, &windows, false, typed("another"));
    harness.run_steps(3);
    assert_eq!(draft(&harness, "main").as_deref(), Some("half an"));
    assert_eq!(draft(&harness, "other").as_deref(), Some("another"));

    // A question that is over takes its own draft with it.
    harness.state_mut().other.app.session.questions.clear();
    harness.run_steps(2);
    assert_eq!(draft(&harness, "main").as_deref(), Some("half an"));
    assert_eq!(draft(&harness, "other"), None);
}

#[test]
fn a_control_of_a_question_or_plan_has_the_keyboard_of_its_window() {
    let (mut harness, windows) = two_sessions(asking_pane("main"), asking_pane("other"));
    // The frames are counted per window, so let the counts differ.
    harness.get_by_label(ANSWER_LABEL).click();
    harness.run_steps(3);
    let state = harness.state();
    assert_eq!(state.main.question.as_deref(), Some("question of main"));
    assert_eq!(state.other.question, None);
    windows.click(other_window(), ANSWER_LABEL);
    harness.run_steps(3);
    let state = harness.state();
    assert_eq!(state.main.question.as_deref(), Some("question of main"));
    assert_eq!(state.other.question.as_deref(), Some("question of other"));

    let pane = |id| {
        let mut pane = empty_pane(id);
        pane.app.session.plan_approval_pending = Some(PlanApprovalState {
            plan_text: "1. Read the code".to_string(),
            anchor: None,
        });
        pane
    };
    let (mut harness, _windows) = two_sessions(pane("main"), pane("other"));
    harness.get_by_label(plan_widget::REJECT).focus();
    harness.run_steps(3);
    assert!(harness.state().main.has_plan_button);
    assert!(!harness.state().other.has_plan_button);
}

#[test]
fn each_completion_list_keeps_its_scroll_position() {
    let pane = |id, selected| {
        let mut pane = empty_pane(id);
        pane.app.session.input = "/".to_string();
        pane.app.input_edited(1);
        pane.app.slash_menu.as_mut().expect("the menu").selected = selected;
        pane
    };
    // Another highlighted row, so that the lists differ.
    let (mut harness, windows) = two_sessions(pane("main", 0), pane("other", 1));
    let first = {
        let menu = harness.state().main.app.slash_menu.as_ref();
        let entry = &menu.expect("the menu").matches[0];
        format!("/{}  {}", entry.trigger, entry.description)
    };
    let shows_first = |harness: &Harness<'_, TwoSessions>| harness.query_by_label(&first).is_some();
    assert!(shows_first(&harness));
    let list = harness.get_by_label(SLASH_LABEL).rect();
    let down = wheel(list.center(), -10_000.0);
    send(&mut harness, &windows, true, down);
    harness.run_steps(3);
    assert!(
        !shows_first(&harness),
        "it went back to the highlighted row"
    );
}

#[test]
fn a_right_click_belongs_to_the_transcript_of_its_window() {
    let pane = |id| SessionPane::new(id, many_messages(id, 3));
    let (mut harness, windows) = two_sessions(pane("main"), pane("other"));
    let clicks = |harness: &Harness<'_, TwoSessions>| {
        let state = harness.state();
        (state.main.right_clicks, state.other.right_clicks)
    };
    let right = || click_inside(egui::PointerButton::Secondary);
    send(&mut harness, &windows, false, right());
    assert_eq!(clicks(&harness), (0, 1));
    send(&mut harness, &windows, true, right());
    assert_eq!(clicks(&harness), (1, 1));

    // The menu of the main window covers its own transcript, and no other one.
    harness.state_mut().main.has_dialogs = true;
    harness.state_mut().main.call = Some(|ctx, app| context_menu::open_transcript(ctx, app, None));
    harness.run();
    assert!(harness.query_by_label(CONTEXT_MENU_LABEL).is_some());
    send(&mut harness, &windows, false, right());
    assert_eq!(clicks(&harness), (1, 2));
    send(&mut harness, &windows, true, right());
    assert_eq!(clicks(&harness), (1, 2));
}

#[test]
fn text_selected_in_each_transcript_is_kept_for_its_window() {
    let pane = |id: &str| {
        let text = format!("text of {id}");
        SessionPane::new(id, vec![Message::user_text(id, text)])
    };
    let (mut harness, windows) = two_sessions(pane("main"), pane("other"));
    let text = harness.get_by_label("text of main").rect();
    let inset = egui::vec2(1.0, 0.0);
    let (from, to) = (text.left_center() + inset, text.right_center() - inset);
    send(&mut harness, &windows, true, drag(from, to));
    let to = to + egui::vec2(60.0, 0.0);
    for event in drag(from, to) {
        send(&mut harness, &windows, false, [event]);
    }
    let selected = context_menu::selected_transcript_text(&harness.ctx);
    assert_eq!(selected.as_deref(), Some("text of main"));
    harness.state_mut().other.call = Some(|ctx, _| {
        let selected = context_menu::selected_transcript_text(ctx);
        let selected = selected.expect("selected in this window");
        assert!(selected.ends_with("of other"), "{selected}");
    });
    harness.step();
    assert!(harness.state().other.call.is_none());
}

/// Two sessions with the dialogs in both windows, and that about quitting open
/// in the main one.
fn asking_to_quit() -> (Harness<'static, TwoSessions>, FakeWindows) {
    let pane = |id| {
        let mut pane = empty_pane(id);
        pane.has_dialogs = true;
        pane
    };
    let mut main = pane("main");
    main.app.quit_confirm_open = true;
    two_sessions(main, pane("other"))
}

#[test]
fn a_dialog_of_one_window_gives_the_other_prompt_no_keyboard() {
    let (mut harness, _windows) = asking_to_quit();
    assert!(!harness.state().other.has_prompt);
    harness.state_mut().main.app.quit_confirm_open = false;
    harness.run_steps(3);
    assert!(harness.state().main.has_prompt, "it closed in this window");
    assert!(!harness.state().other.has_prompt);
}

#[test]
fn a_window_without_a_dialog_leaves_the_one_of_another_window_its_clicks() {
    let (mut harness, _windows) = asking_to_quit();
    // A question that has just come up takes no click, and it must not look new
    // because the other window shows none.
    harness.get_by_label(QUIT_CANCEL).click();
    harness.run_steps(5);
    let keys = dialogs::take_keys(&harness.ctx);
    assert!(!keys.is_empty(), "the button sends its keys");
}

#[test]
fn a_prompt_is_locked_while_the_main_window_asks_about_a_workflow() {
    // Both know of the question, as the one App does; the main window draws it.
    let pane = |id| {
        let mut pane = empty_pane(id);
        pane.app.workflow_editor.question = Some(Question::Unsaved(Next::Close));
        pane
    };
    let mut main = pane("main");
    main.has_dialogs = true;
    let (mut harness, windows) = two_sessions(main, pane("other"));
    windows.click(other_window(), PROMPT_LABEL);
    harness.run_steps(5);
    let typed = [egui::Event::Text("x".to_string())];
    send(&mut harness, &windows, false, typed);
    assert_eq!(harness.state().other.app.session.input, "");
}

/// The characters selected in the prompt of the main window, and of the other one.
fn selected_in_prompts(ctx: &egui::Context) -> [Option<(usize, usize)>; 2] {
    let main = prompt_id(ctx);
    [main, main.with(other_window())].map(|prompt| {
        let state = egui::TextEdit::load_state(ctx, prompt)?;
        let range = state.cursor.char_range()?;
        Some((range.secondary.index.0, range.primary.index.0))
    })
}

#[test]
fn a_right_press_in_one_prompt_leaves_the_other_one() {
    let pane = |id, draft: &str, cursor| {
        let mut pane = empty_pane(id);
        pane.app.session.input = draft.to_string();
        pane.app.session.input_cursor = cursor;
        pane
    };
    let (main, other) = (pane("main", "main draft", 4), pane("other", "other", 2));
    let (mut harness, windows) = two_sessions(main, other);
    windows.click(other_window(), PROMPT_LABEL);
    harness.run();
    let ctrl = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
    send(&mut harness, &windows, false, key_press(egui::Key::A, ctrl));
    let expected = [Some((4, 4)), Some((0, 5))];
    assert_eq!(selected_in_prompts(&harness.ctx), expected);

    let role = egui::accesskit::Role::MultilineTextInput;
    let prompt = windows.rect(other_window(), role, PROMPT_LABEL);
    let pos = prompt.left_center() + egui::vec2(6.0, 0.0);
    let right = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    windows.push(other_window(), egui::Event::PointerMoved(pos));
    windows.push(other_window(), right(true));
    for frame in 0..4 {
        harness.step();
        assert_eq!(selected_in_prompts(&harness.ctx), expected, "frame {frame}");
    }
    windows.push(other_window(), right(false));
    harness.run_steps(3);
    assert_eq!(selected_in_prompts(&harness.ctx), expected);
    let state = harness.state();
    assert_eq!(state.main.app.session.input_cursor, 4);
    assert_eq!(state.other.app.session.input, "other");
}

/// The labels of the text fields, one in each window.
const FIELDS: [&str; 2] = ["Name", "Folder"];

/// An entry of the menu of a text field.
const FIELD_MENU: &str = "Select all";

/// A text field in each window, and what is known of the Escape key there.
struct TwoFields {
    app: App,
    texts: [String; 2],
    is_open: bool,
    /// Whether Escape was left for what is behind the menu.
    escapes: [bool; 2],
}

impl TwoFields {
    /// Draw window `index` as the shell does: the dialogs look at the keys first.
    fn draw(&mut self, ui: &mut egui::Ui, index: usize) {
        dialogs::prepare(ui.ctx(), &mut self.app);
        self.escapes[index] |= ui.input(|i| i.key_pressed(egui::Key::Escape));
        let palette = palette_for(&self.app, ui.ctx());
        outlined_text_field(
            ui,
            &palette,
            FIELDS[index],
            &mut self.texts[index],
            None,
            false,
        );
    }
}

#[test]
fn escape_closes_the_field_menu_of_its_own_window() {
    let mut harness = Harness::builder().build_ui_state(
        |ui, state: &mut TwoFields| {
            state.draw(ui, 0);
            if state.is_open {
                show_other_window(ui.ctx(), |ui| state.draw(ui, 1));
            }
        },
        TwoFields {
            app: support::make_app(),
            texts: ["main", "other"].map(str::to_string),
            is_open: false,
            escapes: [false; 2],
        },
    );
    let windows = FakeWindows::install(&harness.ctx);
    harness.state_mut().is_open = true;
    harness.run();
    harness.get_by_label(FIELDS[0]).click_secondary();
    harness.run();
    windows.right_click(other_window(), |label| label == FIELDS[1]);
    harness.run();
    let are_open = |harness: &Harness<'_, TwoFields>| {
        let in_main = harness.query_by_label(FIELD_MENU).is_some();
        [in_main, windows.has_label(other_window(), FIELD_MENU)]
    };
    assert_eq!(are_open(&harness), [true, true]);

    let escape = || key_press(egui::Key::Escape, egui::Modifiers::NONE);
    send(&mut harness, &windows, true, escape());
    assert_eq!(are_open(&harness), [false, true]);
    send(&mut harness, &windows, false, escape());
    assert_eq!(are_open(&harness), [false, false]);
    assert_eq!(harness.state().escapes, [false; 2], "the menus take it");
}
