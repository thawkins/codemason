//! The `DESK` switch in the app: only the button of its dialog turns it on.

// `std::env::set_var` is unsafe in edition 2024.
#![allow(unsafe_code)]
// The lock of the environment is held for the whole test, on purpose.
#![allow(clippy::await_holding_lock, clippy::future_not_send)]

use std::collections::BTreeSet;
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::Result;
use codemason_agent::desk::{self, DeskCapture};
use codemason_app_core::app::{App, UiCommand, slash_runs_mid_turn};
use codemason_config::desk::{DeskConfig, is_on};
use codemason_config::{Config, yolo};

#[path = "support/mod.rs"]
mod support;

/// Windows made up in memory.
#[derive(Default)]
struct Fake {
    open: Mutex<BTreeSet<u32>>,
    last: Mutex<u32>,
    /// The person cancels the dialog of the desktop.
    cancels: AtomicBool,
    /// The dialog of the desktop stays open while this is held.
    gate: tokio::sync::Mutex<()>,
    ended: AtomicBool,
}

#[async_trait::async_trait]
impl DeskCapture for Fake {
    async fn add(&self) -> Result<Option<u32>> {
        let _gate = self.gate.lock().await;
        if self.cancels.load(SeqCst) {
            return Ok(None);
        }
        let mut last = self.last.lock().unwrap();
        *last += 1;
        self.open.lock().unwrap().insert(*last);
        Ok(Some(*last))
    }
    async fn look(&self, _: u32) -> Result<Option<Vec<u8>>> {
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
        self.ended.store(true, SeqCst);
    }
}

/// An app with a config, a home and a desktop of its own. `DESK` is off.
struct Rig {
    app: App,
    fake: Arc<Fake>,
    old: Vec<(&'static str, Option<std::ffi::OsString>)>,
    config: std::path::PathBuf,
    _home: tempfile::TempDir,
    _env: std::sync::MutexGuard<'static, ()>,
}

impl Rig {
    async fn new() -> Self {
        static FAKE: OnceLock<Arc<Fake>> = OnceLock::new();
        let env = crate::global_env_lock();
        let fake = Arc::clone(FAKE.get_or_init(|| {
            let fake = Arc::new(Fake::default());
            assert!(desk::use_capture(Arc::clone(&fake) as Arc<dyn DeskCapture>));
            fake
        }));
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/temp");
        std::fs::create_dir_all(&root).unwrap();
        let home = tempfile::Builder::new()
            .prefix("desk-app-")
            .tempdir_in(root)
            .unwrap();
        let config = home.path().join("codemason.json");
        std::fs::write(&config, "{}").unwrap();
        let mut old = Vec::new();
        for (key, value) in [
            ("HOME", home.path()),
            ("XDG_DATA_HOME", home.path()),
            ("XDG_CONFIG_HOME", home.path()),
        ] {
            old.push((key, std::env::var_os(key)));
            // SAFETY: `global_env_lock` keeps the other tests of this process out.
            unsafe { std::env::set_var(key, value) };
        }
        Config::set_config_write_target(Some(config.clone()));
        desk::desk().stop_all().await;
        fake.cancels.store(false, SeqCst);
        fake.ended.store(false, SeqCst);
        codemason_config::desk::start(&DeskConfig::default(), false);
        let mut app = support::make_app();
        app.set_desk_supported(true);
        app.session.session_id = Some("desk".to_string());
        Self {
            app,
            fake,
            old,
            config,
            _home: home,
            _env: env,
        }
    }

    fn saved(&self) -> DeskConfig {
        let text = std::fs::read_to_string(&self.config).unwrap();
        let config: serde_json::Value = serde_json::from_str(&text).unwrap();
        serde_json::from_value(config.get("desk").cloned().unwrap_or_default()).unwrap_or_default()
    }

    /// Lets the background work go on until `is_done`.
    async fn wait(&mut self, is_done: impl Fn(&App) -> bool) {
        for _ in 0..500 {
            self.app.poll_desk();
            if is_done(&self.app) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("it did not happen");
    }

    async fn add(&mut self) {
        let count = desk::desk().windows().len();
        self.app.add_desk_window();
        self.wait(|app| {
            let view = app.desk_view().unwrap();
            view.windows.len() == count + 1 && view.windows.iter().all(|it| it.picture.is_some())
        })
        .await;
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        codemason_config::desk::start(&DeskConfig::default(), false);
        Config::set_config_write_target(None);
        for (key, value) in self.old.drain(..) {
            // SAFETY: the lock is still held.
            unsafe {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
    }
}

fn last_text(app: &App) -> String {
    let parts = app.session.messages.last().map(|it| it.parts.as_slice());
    let texts = parts.unwrap_or_default().iter().filter_map(|it| match it {
        codemason_agent::message::MessagePart::Text { text } => Some(text.as_str()),
        _ => None,
    });
    texts.collect()
}

#[tokio::test]
async fn desk_on_as_a_command_only_opens_the_dialog() {
    let mut rig = Rig::new().await;
    for line in [
        "/desk on",
        "/desk windows",
        "/desk ON now",
        "/desk on --yes",
    ] {
        rig.app.execute_slash_command(line).await;
        let view = rig.app.desk_view().expect("the dialog is open");
        assert!(!view.is_on && !is_on(), "{line}");
        rig.app.close_desk();
    }
    // One that waited for the end of a turn, as a loop or the queue hands it over.
    rig.app
        .run_or_queue_slash_command("/desk on".to_string())
        .await;
    assert!(rig.app.desk_view().is_some() && !is_on());
    rig.app.close_desk();
    rig.app.session.input = "/desk on".to_string();
    rig.app.session.input_cursor = 8;
    let enter = codemason_app_core::input_event::KeyInput {
        key: codemason_app_core::input_event::Key::Enter,
        mods: codemason_app_core::input_event::Modifiers::NONE,
    };
    rig.app.handle_key(enter).await;
    assert!(rig.app.desk_view().is_some() && !is_on());
    // Nor does a key in the dialog.
    rig.app.handle_key(enter).await;
    assert!(!is_on());
    assert_eq!(rig.saved(), DeskConfig::default());
}

#[tokio::test]
async fn no_ui_command_turns_it_on() {
    let mut rig = Rig::new().await;
    rig.app.run_ui_command(UiCommand::Desk).await;
    assert!(rig.app.desk_view().is_some());
    assert!(!is_on());
}

#[tokio::test]
async fn yolo_does_not_turn_it_on() {
    let mut rig = Rig::new().await;
    let was = yolo::is_enabled();
    rig.app.execute_slash_command("/yolo on").await;
    assert!(yolo::is_enabled());
    rig.app.execute_slash_command("/desk on").await;
    assert!(!is_on());
    yolo::persist_yolo(was).unwrap();
}

#[tokio::test]
async fn the_button_turns_it_on_and_saves_the_proof() {
    let mut rig = Rig::new().await;
    rig.app.open_desk();
    rig.app.turn_desk_on();
    let view = rig.app.desk_view().unwrap();
    assert!(view.is_on && view.problem.is_none(), "{:?}", view.problem);
    let saved = rig.saved();
    assert!(saved.on && rig.app.storage.is_desk_proof(&saved.proof));

    // The next start of the app takes it over.
    codemason_config::desk::start(&DeskConfig::default(), false);
    rig.app.start_desk(&saved);
    assert!(is_on() && !rig.app.notice_open);
}

#[tokio::test]
async fn what_cannot_be_saved_is_on_until_the_app_ends_and_says_so() {
    let mut rig = Rig::new().await;
    std::fs::write(&rig.config, "{ this is not a config").unwrap();
    rig.app.open_desk();
    rig.app.turn_desk_on();
    let view = rig.app.desk_view().unwrap();
    assert!(view.is_on);
    assert!(view.problem.unwrap().contains("until the app ends"));
}

#[tokio::test]
async fn desk_off_works_as_a_command() {
    assert!(
        slash_runs_mid_turn("/desk off"),
        "it cannot wait for a turn"
    );
    let mut rig = Rig::new().await;
    rig.app.open_desk();
    rig.app.turn_desk_on();
    let proof = rig.saved().proof;
    rig.add().await;
    rig.app.execute_slash_command("/desk off").await;
    assert!(!is_on());
    assert!(desk::desk().windows().is_empty());
    assert_eq!(rig.saved(), DeskConfig::default());
    assert!(!rig.app.storage.is_desk_proof(&proof), "no copy is valid");
}

#[tokio::test]
async fn a_window_chosen_after_it_was_turned_off_is_not_shared() {
    let mut rig = Rig::new().await;
    rig.app.open_desk();
    rig.app.turn_desk_on();
    let fake = Arc::clone(&rig.fake);
    let gate = fake.gate.lock().await;
    rig.app.add_desk_window();
    assert!(rig.app.desk_view().unwrap().is_choosing);
    // The dialog of the desktop is open, and all sharing has ended, before the person
    // chooses.
    tokio::time::sleep(Duration::from_millis(20)).await;
    fake.ended.store(false, SeqCst);
    rig.app.turn_desk_off();
    rig.wait(|_| fake.ended.load(SeqCst)).await;
    drop(gate);
    rig.wait(|app| !app.desk_view().unwrap().is_choosing).await;
    assert!(desk::desk().windows().is_empty());
    assert!(fake.open.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_command_alone_shows_the_state() {
    let mut rig = Rig::new().await;
    rig.app.execute_slash_command("/desk").await;
    assert!(rig.app.desk_view().is_none());
    assert!(last_text(&rig.app).contains("DESK is off"));
    rig.app.open_desk();
    rig.app.turn_desk_on();
    rig.add().await;
    rig.app.close_desk();
    rig.app.execute_slash_command("/desk status").await;
    let text = last_text(&rig.app);
    assert!(
        text.contains("DESK is on") && text.contains("Window 1"),
        "{text}"
    );
}

#[tokio::test]
async fn a_start_with_an_unproven_value_says_so_once() {
    let mut rig = Rig::new().await;
    let forged = DeskConfig {
        on: true,
        proof: "ab".repeat(32),
    };
    std::fs::write(
        &rig.config,
        serde_json::json!({"desk": forged, "yolo": false}).to_string(),
    )
    .unwrap();
    rig.app.start_desk(&forged);
    assert!(!is_on());
    assert!(rig.app.notice_open);
    assert!(rig.app.notice_message.contains("DESK"));
    // The next start has nothing to report.
    assert_eq!(rig.saved(), DeskConfig::default());
}

#[tokio::test]
async fn cancelling_the_desktop_dialog_changes_nothing() {
    let mut rig = Rig::new().await;
    rig.app.open_desk();
    rig.app.turn_desk_on();
    rig.add().await;
    rig.fake.cancels.store(true, SeqCst);
    rig.app.add_desk_window();
    rig.wait(|app| !app.desk_view().unwrap().is_choosing).await;
    let view = rig.app.desk_view().unwrap();
    assert!(view.is_on && view.problem.is_none());
    assert_eq!(view.windows.len(), 1);
}

#[tokio::test]
async fn a_window_can_be_renamed_and_stopped() {
    let mut rig = Rig::new().await;
    rig.app.open_desk();
    rig.app.turn_desk_on();
    rig.add().await;
    rig.add().await;
    let ids: Vec<u32> = rig
        .app
        .desk_view()
        .unwrap()
        .windows
        .iter()
        .map(|it| it.id)
        .collect();
    assert!(rig.app.rename_desk_window(ids[0], "Browser"));
    rig.app.stop_desk_window(ids[1]);
    rig.wait(|app| app.desk_view().unwrap().windows.len() == 1)
        .await;
    assert_eq!(rig.app.desk_view().unwrap().windows[0].name, "Browser");
}

#[tokio::test]
async fn quitting_ends_the_helper() {
    let mut rig = Rig::new().await;
    rig.app.open_desk();
    rig.app.turn_desk_on();
    rig.add().await;
    let processor = Arc::clone(&rig.app.session_processor);
    rig.fake.ended.store(false, SeqCst);
    rig.app
        .stop_services_on_quit_within(&processor, Duration::from_millis(200))
        .await;
    assert!(rig.fake.ended.load(SeqCst));
    assert!(is_on(), "it stays on for the next start");
}

#[tokio::test]
async fn without_support_the_command_says_why() {
    let mut rig = Rig::new().await;
    rig.app.set_desk_supported(false);
    rig.app.execute_slash_command("/desk on").await;
    assert!(rig.app.desk_view().is_none());
    assert!(last_text(&rig.app).contains("works on Linux only"));
}
