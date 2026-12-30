//! The dialog and the chip of the `DESK` switch (`codemason_gui::dialogs::desk`).

// The lock of the environment is held for the whole test, on purpose.
#![allow(clippy::await_holding_lock)]

use std::collections::BTreeSet;
use std::io::Cursor;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::Result;
use codemason_agent::desk::{self, DeskCapture};
use codemason_app_core::app::App;
use codemason_app_core::log_channel::tui_log_channel;
use codemason_config::desk::{DeskConfig, is_on, start, turn_on_for_now};
use codemason_gui::Shell;
use codemason_gui::dialogs::desk::{
    ADD_WINDOW, CLOSE, DESK_TITLE, NAME, NO_PICTURE, NO_WINDOWS, STOP_SHARING, TURN_OFF, TURN_ON,
};
use codemason_gui::keys::default_keymap;
use codemason_gui::panels::status_bar::DETAILS_LABEL;
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

#[path = "support/mod.rs"]
mod support;

/// Windows made up in memory. The second one has nothing to see.
#[derive(Default)]
struct Fake {
    open: Mutex<BTreeSet<u32>>,
    last: Mutex<u32>,
}

#[async_trait::async_trait]
impl DeskCapture for Fake {
    async fn add(&self) -> Result<Option<u32>> {
        let mut last = self.last.lock().unwrap();
        *last += 1;
        self.open.lock().unwrap().insert(*last);
        Ok(Some(*last))
    }
    async fn look(&self, window: u32) -> Result<Option<Vec<u8>>> {
        if window.is_multiple_of(2) {
            return Ok(None);
        }
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(30, 20).write_to(&mut bytes, image::ImageFormat::Png)?;
        Ok(Some(bytes.into_inner()))
    }
    async fn stop(&self, window: u32) -> Result<()> {
        self.open.lock().unwrap().remove(&window);
        Ok(())
    }
    fn is_open(&self, window: u32) -> bool {
        self.open.lock().unwrap().contains(&window)
    }
    async fn end(&self) {
        self.open.lock().unwrap().clear();
    }
}

struct Rig {
    harness: Harness<'static, Shell>,
    runtime: tokio::runtime::Runtime,
    _config: support::ScratchGlobalConfig,
}

/// The whole window, with `count` shared windows; `DESK` is on if there is one.
fn rig(count: usize, configure: impl FnOnce(&mut App)) -> Rig {
    static CAPTURE: OnceLock<()> = OnceLock::new();
    let config = support::scratch_global_config("{}");
    CAPTURE.get_or_init(|| assert!(desk::use_capture(Arc::new(Fake::default()))));
    start(&DeskConfig::default(), false);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        desk::desk().stop_all().await;
        for _ in 0..count {
            desk::desk().add().await.unwrap();
        }
    });
    if count > 0 {
        turn_on_for_now();
    }
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        app.set_desk_supported(true);
        configure(&mut app);
        app
    };
    let (_events, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs, logs) = tui_log_channel(16);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let harness = Harness::builder()
        .with_size(egui::vec2(1600.0, 900.0))
        .allow_missing_glyphs()
        .with_context_setup(|ctx| egui_extras::install_image_loaders(ctx))
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    let mut rig = Rig {
        harness,
        runtime,
        _config: config,
    };
    rig.settle();
    rig
}

impl Drop for Rig {
    fn drop(&mut self) {
        start(&DeskConfig::default(), false);
    }
}

impl Rig {
    /// Lets the tasks and the housekeeping of the app go on.
    fn settle(&mut self) {
        for _ in 0..12 {
            std::thread::sleep(Duration::from_millis(20));
            self.harness.step();
        }
    }

    fn click(&mut self, label: &str) {
        self.harness
            .get_by_role_and_label(Role::Button, label)
            .click();
        self.settle();
    }

    fn has(&self, label: &str) -> bool {
        self.harness.query_all_by_label(label).next().is_some()
    }

    fn is_open(&self) -> bool {
        self.harness
            .query_by_role_and_label(Role::Dialog, DESK_TITLE)
            .is_some()
    }
}

#[test]
fn the_chip_shows_the_number_of_windows() {
    let rig = rig(2, |_| {});
    assert!(rig.has("DESK 2"));
    drop(rig);
    let mut rig = self::rig(0, |_| {});
    assert!(!rig.has("DESK"), "off, it is in the details only");
    turn_on_for_now();
    rig.settle();
    assert!(rig.has("DESK"));
}

#[test]
fn a_click_on_the_chip_opens_the_dialog() {
    let mut rig = rig(0, |_| {});
    rig.harness.get_by_label(DETAILS_LABEL).click();
    rig.settle();
    rig.harness.get_by_label("DESK").click();
    rig.settle();
    assert!(rig.is_open());
    assert!(!is_on(), "the chip turns nothing on");
    assert!(
        !rig.has("GCF"),
        "the details are closed, not over the dialog"
    );
}

#[test]
fn only_its_button_turns_it_on() {
    let mut rig = rig(0, App::open_desk);
    assert!(rig.is_open());
    for hidden in [ADD_WINDOW, TURN_OFF, STOP_SHARING] {
        assert!(!rig.has(hidden), "{hidden}");
    }
    let close = rig.harness.get_by_role_and_label(Role::Button, CLOSE);
    assert!(close.accesskit_node().is_focused());
    rig.click(TURN_ON);
    assert!(is_on());
    assert!(rig.has(NO_WINDOWS) && !rig.has(TURN_ON));
    rig.click(ADD_WINDOW);
    assert_eq!(desk::desk().windows().len(), 1);
    rig.click(TURN_OFF);
    assert!(!is_on());
    assert!(desk::desk().windows().is_empty());
    rig.click(CLOSE);
    assert!(!rig.is_open());
}

#[test]
fn enter_and_escape_close_it() {
    for key in [egui::Key::Enter, egui::Key::Escape] {
        let mut rig = rig(0, App::open_desk);
        rig.harness.key_press(key);
        rig.settle();
        assert!(!rig.is_open(), "{key:?}");
        assert!(!is_on());
    }
}

#[test]
fn the_name_can_be_edited() {
    let mut rig = rig(1, App::open_desk);
    let field = rig.harness.get_by_role_and_label(Role::TextInput, NAME);
    field.focus();
    rig.harness.step();
    rig.harness
        .key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    rig.harness.step();
    rig.harness
        .get_by_role_and_label(Role::TextInput, NAME)
        .type_text("My bank");
    rig.harness.step();
    assert_eq!(desk::desk().windows()[0].name, "Window 1", "not finished");
    rig.harness.key_press(egui::Key::Enter);
    rig.settle();
    assert_eq!(desk::desk().windows()[0].name, "My bank");
    assert!(rig.is_open());
}

/// Else the dialog would show a name that models and rules do not know.
#[test]
fn escape_drops_an_edit_of_the_name() {
    let mut rig = rig(1, App::open_desk);
    let field = rig.harness.get_by_role_and_label(Role::TextInput, NAME);
    field.focus();
    rig.harness.step();
    rig.harness
        .get_by_role_and_label(Role::TextInput, NAME)
        .type_text(" bank");
    rig.harness.step();
    rig.harness.key_press(egui::Key::Escape);
    rig.settle();
    assert!(!rig.is_open());
    rig.harness.state_mut().app_mut().open_desk();
    rig.settle();
    let field = rig.harness.get_by_role_and_label(Role::TextInput, NAME);
    let shown = field.accesskit_node().value();
    assert_eq!(shown.as_deref(), Some("Window 1"));
    assert_eq!(desk::desk().windows()[0].name, "Window 1");
}

#[test]
fn each_window_has_a_picture_and_a_stop_button() {
    let mut rig = rig(2, App::open_desk);
    let windows = desk::desk().windows();
    // One of them shows nothing, as a minimized window does.
    let shown = windows.iter().find(|it| !it.id.is_multiple_of(2)).unwrap();
    assert!(rig.has(&format!("Picture of {}", shown.name)));
    assert!(rig.has(NO_PICTURE));
    let stops = rig
        .harness
        .get_all_by_role_and_label(Role::Button, STOP_SHARING);
    let stops: Vec<_> = stops.collect();
    assert_eq!(stops.len(), 2);
    stops[0].click();
    rig.settle();
    assert_eq!(desk::desk().windows(), windows[1..]);
}

#[test]
fn without_support_there_is_no_chip() {
    let mut rig = rig(1, |app| app.set_desk_supported(false));
    assert!(!rig.has("DESK 1"));
    rig.harness.get_by_label(DETAILS_LABEL).click();
    rig.settle();
    assert!(rig.has("GCF"));
    assert!(!rig.has("DESK 1") && !rig.has("DESK"));
    let _ = &rig.runtime;
}

/// Pictures of the dialog for a person to review (`crate::screenshots`).
#[cfg(feature = "screenshots")]
#[test]
fn screenshots_of_the_desk_dialog() {
    use crate::screenshots::{NORMAL, SMALLEST, Theme, picture};
    for (name, count, size) in [
        ("off", 0, NORMAL),
        ("on", 2, NORMAL),
        ("small", 2, SMALLEST),
    ] {
        for theme in Theme::ALL {
            let made = rig(count, |_| {});
            let mut app = {
                let _enter = made.runtime.enter();
                let mut app = support::make_app();
                app.set_desk_supported(true);
                app.open_desk();
                app
            };
            std::thread::sleep(Duration::from_millis(200));
            app.poll_desk();
            let draw = move |ui: &mut egui::Ui, _: &codemason_gui::palette::Palette| {
                egui_extras::install_image_loaders(ui.ctx());
                codemason_gui::dialogs::desk::show(ui.ctx(), &mut app);
            };
            picture(40, &format!("desk-{name}"), size, theme, draw, |harness| {
                for _ in 0..10 {
                    std::thread::sleep(Duration::from_millis(20));
                    harness.step();
                }
            });
        }
    }
}
