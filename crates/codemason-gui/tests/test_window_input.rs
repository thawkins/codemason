//! Each window has its own keyboard and mouse input.

#[path = "support/windows.rs"]
mod windows;

use codemason_gui::dialogs::context_menu;
use codemason_gui::dock_tabs;
use codemason_gui::panels::keyboard_owner;
use egui::{ViewportBuilder, ViewportId};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use windows::FakeWindows;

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
    // Drag over the whole text.
    let text = harness.get_by_label("Transcript").rect();
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    harness.event(egui::Event::PointerMoved(text.left_center()));
    harness.event(button(text.left_center(), true));
    harness.event(egui::Event::PointerMoved(text.right_center()));
    harness.event(button(text.right_center(), false));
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
