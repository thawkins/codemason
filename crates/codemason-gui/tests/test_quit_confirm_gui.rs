//! Tests for the quit confirmation (`codemason_gui::dialogs::confirm::show_quit`).
//!
//! Covers the dialog `/quit`, `/exit`, the File tab's `Quit`, Ctrl+D after
//! Ctrl+C and the window close all share:
//! - it names how many sessions are open and how many agent turns would be
//!   cancelled (`quit_confirm_body`, `App::quit_confirmation_counts`),
//! - it opens with `Cancel` selected, so a stray `Enter` quits nothing,
//! - `Quit` stops the app and `Cancel` keeps it running with its turn intact,
//! - it takes the keyboard over the input buffer behind it.
//!
//! Every test drives the whole [`Shell`] frame, so the dialog dispatch, the
//! key router and app-core's key handling run together. Assertions use
//! egui_kittest accessibility queries only.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::{App, SessionView};
use codemason_app_core::log_channel::tui_log_channel;
use codemason_gui::Shell;
use codemason_gui::dialogs::confirm::{
    QUIT_ACTION, QUIT_CANCEL, QUIT_CONFIRM_TITLE, quit_confirm_body,
};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// The session the tests' work belongs to.
const SESSION: &str = "session-quit";

/// A shell over `app`, and the runtime driving it.
fn rig(configure: impl FnOnce(&mut App)) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        app.session.session_id = Some(SESSION.to_string());
        configure(&mut app);
        app
    };
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(16);
    let shell = Shell::new(app).with_sources(events, logs, runtime.handle().clone());
    // The About overlay one test opens draws a status glyph the test font
    // stack has no face for; kittest fails a frame on any tofu otherwise.
    let harness = Harness::builder()
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    (runtime, harness)
}

/// Park a background session on `app` that is running a turn or not.
fn park_background(app: &mut App, id: &str, running: bool) {
    let mut view = SessionView::new(
        app.session.agent_name.clone(),
        app.session.agent_info.clone(),
        0,
    );
    view.session_id = Some(id.to_string());
    view.is_processing = running;
    app.background.insert_front(view);
}

/// Whether the quit confirmation is shown.
fn shown(harness: &Harness<'static, Shell>) -> bool {
    harness
        .query_by_role_and_label(Role::Dialog, QUIT_CONFIRM_TITLE)
        .is_some()
}

// ---------------------------------------------------------------------------
// The body the dialog names
// ---------------------------------------------------------------------------

#[test]
fn test_body_names_the_open_sessions() {
    assert_eq!(
        quit_confirm_body(1, 0),
        "1 active session will be closed. No agent turn is running."
    );
    assert_eq!(
        quit_confirm_body(3, 0),
        "3 active sessions will be closed. No agent turn is running."
    );
}

#[test]
fn test_body_names_the_running_turns() {
    assert_eq!(
        quit_confirm_body(3, 1),
        "3 active sessions will be closed. 1 agent turn is running and will be cancelled."
    );
    assert_eq!(
        quit_confirm_body(2, 2),
        "2 active sessions will be closed. 2 agent turns are running and will be cancelled."
    );
}

// ---------------------------------------------------------------------------
// The dialog itself
// ---------------------------------------------------------------------------

#[test]
fn test_dialog_names_the_counts_it_was_asked_with() {
    let (_runtime, mut harness) = rig(|app| {
        park_background(app, "bg-1", false);
        park_background(app, "bg-2", true);
        app.session.is_processing = true;
        app.request_quit();
    });
    harness.run();

    assert!(shown(&harness), "the confirmation is drawn");
    harness.get_by_label(&quit_confirm_body(3, 2));
    assert!(harness.state().app().is_running, "nothing stopped yet");
}

#[test]
fn test_cancel_keeps_the_app_and_its_turn() {
    let (_runtime, mut harness) = rig(|app| {
        app.session.is_processing = true;
        app.request_quit();
    });
    harness.run();

    harness.get_by_label(QUIT_CANCEL).click();
    harness.step();
    harness.step();

    assert!(!shown(&harness), "Cancel dismisses the dialog");
    assert!(harness.state().app().is_running);
    assert!(
        harness.state().app().session.is_processing,
        "the running turn is untouched"
    );
}

#[test]
fn test_quit_stops_the_app() {
    let (_runtime, mut harness) = rig(|app| app.request_quit());
    harness.run();

    harness.get_by_label(QUIT_ACTION).click();
    harness.step();
    harness.step();

    assert!(!harness.state().app().is_running, "Quit stops the app");
}

#[test]
fn test_the_input_buffer_is_locked_while_the_dialog_asks() {
    let (_runtime, mut harness) = rig(|app| {
        app.request_quit();
    });
    harness.run();

    assert!(
        harness.state().app().is_input_locked(),
        "the dialog is a modal overlay"
    );
    assert!(
        harness.state().app().session.input.is_empty(),
        "no character reached the buffer behind it"
    );
}

// ---------------------------------------------------------------------------
// The dialog owns the keyboard whatever it covers
// ---------------------------------------------------------------------------

/// Press and release `key`, as egui-winit sends one press, then draw the
/// frames the press needs: one to route it through the key router and one for
/// the dialog's answer to settle. `Harness::run` is no use here because the
/// App keeps asking for a repaint while it runs.
fn press_key(harness: &mut Harness<'static, Shell>, key: egui::Key) {
    let input = harness.input_mut();
    for pressed in [true, false] {
        input.events.push(egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
    }
    harness.step();
    harness.step();
}

#[test]
fn test_enter_reaches_the_dialog_over_a_hidden_theme_editor() {
    // The theme editor is drawn with egui's own focus keys (Tab, Enter,
    // Space), and `Prompt::prepare` grants those to it through
    // `widget_keys`. The quit confirmation is drawn instead of the editor, so
    // that grant must not survive: Enter and Tab are the dialog's.
    let (_runtime, mut harness) = rig(|app| {
        app.open_theme_editor("nord");
        app.request_quit();
    });
    harness.run();
    assert!(
        harness.state().app().theme_editor.is_some(),
        "the editor is still open behind the dialog, not dismissed by it"
    );

    // The dialog opens on `Cancel`, so Enter must take that and keep the app
    // running: it is the dialog's Enter, not one the hidden editor took.
    press_key(&mut harness, egui::Key::Enter);

    assert!(
        !shown(&harness),
        "Enter answered the dialog, so the dialog closed"
    );
    assert!(
        harness.state().app().is_running,
        "Enter took the default `Cancel`, as the dialog's own selection says"
    );
    assert!(
        harness.state().app().theme_editor.is_some(),
        "the editor came back with the answer, unedited"
    );
}

#[test]
fn test_arrows_reach_the_dialog_over_a_hidden_editor_field() {
    // A focused field behind the dialog keeps typing and Left/Right in
    // `Focus::Modal`, but the dialog's Left/Right move its selection. With the
    // field's keys withheld, Right moves the selection to `Quit` and the
    // following Enter quits.
    let (_runtime, mut harness) = rig(|app| {
        app.open_theme_editor("nord");
        app.request_quit();
    });
    harness.run();

    press_key(&mut harness, egui::Key::ArrowRight);
    assert!(
        harness.state().app().quit_confirm_is_quit(),
        "Right selected Quit"
    );

    press_key(&mut harness, egui::Key::Enter);

    assert!(!shown(&harness), "Enter quit through the dialog");
    assert!(
        !harness.state().app().is_running,
        "the dialog's Quit stopped the app"
    );
}

#[test]
fn test_a_composing_field_behind_the_dialog_keeps_none_of_its_keys() {
    // An input method composing in a field the dialog has hidden would take
    // the keys of its composition out of the frame before the router sees
    // them, so the Enter that confirms its word would never answer the dialog.
    // The field's composer must be told nothing is focused while the dialog
    // asks, so the Enter reaches the dialog and takes its default `Cancel`.
    let (_runtime, mut harness) = rig(|app| {
        app.open_theme_editor("nord");
    });
    harness.run();
    harness
        .get_by_label(&codemason_gui::dialogs::theme_editor::hex_label("accent"))
        .click();
    harness.run();
    // The composition is already running in the field when the dialog opens:
    // that is the state a platform input method leaves it in, and the one that
    // makes its next Enter the composition's rather than the dialog's.
    harness
        .input_mut()
        .events
        .push(egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "ni".to_string(),
            active_range_chars: None,
        }));
    harness.step();
    // The Enter that confirms the composed word arrives in the same frame the
    // dialog opens, while the field behind it still holds the focus: the field
    // loses it only on the frame after. This is the one frame in which the
    // field can take the dialog's key, so the test must aim at it.
    harness.state_mut().app_mut().request_quit();
    harness.input_mut().events.extend([
        egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: Some(egui::Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        },
        egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: Some(egui::Key::Enter),
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        },
    ]);
    harness.step();
    harness.step();

    assert!(
        !shown(&harness),
        "Enter reached the dialog rather than the hidden field's composition"
    );
    assert!(
        harness.state().app().is_running,
        "Enter took the dialog's default `Cancel`"
    );
    assert!(
        harness.state().app().theme_editor.is_some(),
        "the editor came back with the answer"
    );
}

#[test]
fn test_an_open_overlay_does_not_take_the_dialogs_keys() {
    // The About overlay renders after the quit confirmation in the shell, so
    // while the dialog asks it is not drawn and holds no keys: the question is
    // the only dialog on screen and its own Esc answers it.
    let (_runtime, mut harness) = rig(|app| {
        app.request_quit();
    });
    harness.run();
    codemason_gui::dialogs::about::open(&harness.ctx);
    harness.step();
    assert!(shown(&harness), "the quit confirmation is on screen");
    assert_eq!(
        codemason_gui::dialogs::active(harness.state().app()),
        Some(codemason_gui::dialogs::ActiveDialog::QuitConfirm),
        "the quit confirmation is the dialog the keyboard reaches"
    );

    // Esc cancels the confirmation rather than closing About.
    press_key(&mut harness, egui::Key::Escape);

    assert!(!shown(&harness), "Esc cancelled the quit confirmation");
    assert!(harness.state().app().is_running, "the app keeps running");
}

// ---------------------------------------------------------------------------
// The emphasised button follows the selection
// ---------------------------------------------------------------------------

/// Whether the button labelled `label` sits on a filled `primary` container,
/// i.e. is drawn as the Material filled (emphasised) button.
fn drawn_filled(harness: &Harness<'static, Shell>, label: &str) -> bool {
    let centre = harness.get_by_label(label).rect().center();
    let palette = codemason_gui::palette::palette_for(harness.state().app(), &harness.ctx);
    let primary = codemason_gui::palette::rgb(palette.m3.primary);
    harness.output().shapes.iter().any(|clipped| {
        matches!(&clipped.shape, egui::Shape::Rect(rect)
            if rect.fill == primary && rect.rect.contains(centre))
    })
}

#[test]
fn test_the_filled_button_is_the_one_enter_picks() {
    let (_runtime, mut harness) = rig(|app| app.request_quit());
    harness.run();
    assert!(
        drawn_filled(&harness, QUIT_CANCEL),
        "Cancel is selected on open"
    );
    assert!(!drawn_filled(&harness, QUIT_ACTION));
    harness.key_press(egui::Key::ArrowRight);
    harness.run();
    assert!(
        drawn_filled(&harness, QUIT_ACTION),
        "Right moves the emphasis"
    );
    assert!(!drawn_filled(&harness, QUIT_CANCEL));
}

/// Whether the button labelled `label` is marked selected for assistive
/// technology.
fn selected_for_screen_readers(harness: &Harness<'static, Shell>, label: &str) -> Option<bool> {
    harness
        .get_by_role_and_label(Role::Button, label)
        .accesskit_node()
        .is_selected()
}

#[test]
fn test_the_enter_target_is_selected_for_screen_readers() {
    let (_runtime, mut harness) = rig(|app| app.request_quit());
    harness.run();
    assert_eq!(
        selected_for_screen_readers(&harness, QUIT_CANCEL),
        Some(true)
    );
    assert_eq!(
        selected_for_screen_readers(&harness, QUIT_ACTION),
        Some(false)
    );
    harness.key_press(egui::Key::ArrowRight);
    harness.run();
    assert_eq!(
        selected_for_screen_readers(&harness, QUIT_ACTION),
        Some(true)
    );
    assert_eq!(
        selected_for_screen_readers(&harness, QUIT_CANCEL),
        Some(false)
    );
}

#[test]
fn test_a_key_that_is_held_down_since_before_does_not_answer() {
    // The Enter that answers another question can still be down when this one
    // opens. The window then repeats the press.
    let (_runtime, mut harness) = rig(|_| {});
    harness.run();
    let hold = |harness: &mut Harness<'static, Shell>| {
        harness.input_mut().events.push(egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: Some(egui::Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
        harness.step();
    };
    hold(&mut harness);
    harness.state_mut().app_mut().request_quit();
    harness.step();
    harness.state_mut().app_mut().quit_confirm_toggle();
    for _ in 0..5 {
        hold(&mut harness);
    }
    assert!(shown(&harness), "the question is still asked");
    assert!(harness.state().app().is_running);
}

#[test]
fn test_a_click_that_began_before_does_not_answer() {
    let (_runtime, mut harness) = rig(|app| app.request_quit());
    harness.run();
    let at = harness.get_by_label(QUIT_ACTION).rect().center();
    harness.state_mut().app_mut().quit_confirm_cancel();
    harness.hover_at(at);
    harness.run_steps(5);
    let push = |harness: &mut Harness<'static, Shell>, pressed: bool| {
        harness.input_mut().events.push(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
    };
    push(&mut harness, true);
    harness.state_mut().app_mut().request_quit();
    harness.run_steps(3);
    push(&mut harness, false);
    harness.run_steps(3);
    assert!(shown(&harness), "the question is still asked");
    assert!(harness.state().app().is_running);

    // The whole click counts.
    push(&mut harness, true);
    push(&mut harness, false);
    harness.step();
    assert!(!harness.state().app().is_running);
}

#[test]
fn test_keys_pressed_before_the_dialog_is_shown_do_not_quit() {
    let (_runtime, mut harness) = rig(|_| {});
    harness.run();
    harness.state_mut().app_mut().request_quit();
    // Both arrive before the first frame that shows the question.
    for key in [egui::Key::ArrowRight, egui::Key::Enter] {
        for pressed in [true, false] {
            harness.input_mut().events.push(egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
        }
    }
    harness.run_steps(3);
    assert!(harness.state().app().is_running);
}

/// A press as egui reports it, with the release.
fn push_key(harness: &mut Harness<'static, Shell>, key: egui::Key) {
    for pressed in [true, false] {
        harness.input_mut().events.push(egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
    }
}

/// The question is closed and asked again before the next drawing: nobody has
/// seen the new one when the arrow arrives, so Enter must not find `Quit`.
#[test]
fn test_a_question_asked_again_before_it_is_drawn_is_a_new_one() {
    use egui::Key;
    let draft = "/quit ";
    for in_one_frame in [true, false] {
        let (_runtime, mut harness) = rig(|app| {
            app.session.input = draft.to_string();
            app.session.input_cursor = draft.len();
            app.request_quit();
        });
        harness.run();
        assert!(shown(&harness));

        if in_one_frame {
            // Escape closes it, and Enter sends the draft behind it.
            push_key(&mut harness, Key::Escape);
            push_key(&mut harness, Key::Enter);
        } else {
            let app = harness.state_mut().app_mut();
            app.quit_confirm_cancel();
            app.request_quit();
        }
        push_key(&mut harness, Key::ArrowRight);
        harness.step();
        let app = harness.state().app();
        assert!(app.quit_confirm_open, "it asks again: {in_one_frame}");
        assert!(!app.quit_confirm_is_quit(), "{in_one_frame}");
        assert_eq!(app.session.input.is_empty(), in_one_frame);

        // It is on the screen now, so the arrows count.
        press_key(&mut harness, Key::ArrowRight);
        assert!(harness.state().app().quit_confirm_is_quit());
        press_key(&mut harness, Key::Enter);
        assert!(!harness.state().app().is_running);
    }
}
