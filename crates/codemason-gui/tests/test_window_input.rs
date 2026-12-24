//! Each window has its own keyboard and mouse input.

#[path = "support/windows.rs"]
mod windows;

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
    assert!(windows.open().is_empty());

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
    assert!(windows.commands(id).is_empty());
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
    assert!(windows.open().is_empty());
}
