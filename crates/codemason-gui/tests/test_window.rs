//! Tests for the window lifecycle (`codemason_gui::platform::window`): the
//! close confirmation while an agent turn runs, and the quit steps a close
//! shares with `/quit`, and the window geometry restore (first launch
//! maximized, then the state the user left).
//!
//! GUI assertions use egui_kittest accessibility queries. A close request is
//! injected as the `ViewportEvent::Close` eframe delivers for the close
//! button, Cmd+Q or the OS. The test owns a tokio runtime it does not enter
//! while the harness runs, because the shell drives the App with
//! `Handle::block_on`.

// Layout values are compared exactly on purpose: the drawing is
// deterministic, and a tolerance would hide an off-by-a-fraction drift.
#![allow(clippy::float_cmp)]

#[path = "support/mod.rs"]
mod support;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use codemason_app_core::app::App;
use codemason_app_core::log_channel::tui_log_channel;
use codemason_gui::Shell;
use codemason_gui::dialogs::confirm::{QUIT_ACTION, QUIT_CANCEL, QUIT_CONFIRM_TITLE};
use codemason_gui::platform::window::{MIN_SIZE, WindowGeometry};
use craft_window::restore::{Monitor, MonitorKey};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// A shell over `app` with sources attached, and the runtime driving it.
fn rig(configure: impl FnOnce(&mut App)) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    rig_with(configure, |shell| shell)
}

/// [`rig`], with `wrap` applied to the shell before the harness takes it.
fn rig_with(
    configure: impl FnOnce(&mut App),
    wrap: impl FnOnce(Shell) -> Shell,
) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        app.session.session_id = Some("session-window".to_string());
        configure(&mut app);
        app
    };
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(16);
    let shell = wrap(Shell::new(app).with_sources(events, logs, runtime.handle().clone()));
    let harness = Harness::builder()
        .with_size(egui::vec2(1000.0, 800.0))
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    (runtime, harness)
}

/// Queue the close request eframe delivers when the user closes the window.
fn request_close(harness: &mut Harness<'static, Shell>) {
    harness
        .input_mut()
        .viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .events
        .push(egui::ViewportEvent::Close);
}

/// The commands the last frame sent to the root window.
fn commands(harness: &Harness<'static, Shell>) -> Vec<egui::ViewportCommand> {
    harness
        .output()
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map(|output| output.commands.clone())
        .unwrap_or_default()
}

/// Whether the quit confirmation is shown.
fn prompt_shown(harness: &Harness<'static, Shell>) -> bool {
    harness
        .query_by_role_and_label(Role::Dialog, QUIT_CONFIRM_TITLE)
        .is_some()
}

/// A per-test scratch directory under `target/temp`.
fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/test_window")
        .join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: a fresh directory per run
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

#[test]
fn test_close_request_with_running_turn_prompts() {
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancel);
    let (_runtime, mut harness) = rig(move |app| {
        app.session.is_processing = true;
        app.session.cancel_flag = Some(flag);
    });
    harness.run();

    // The close is held and the confirmation shown; the turn keeps running.
    request_close(&mut harness);
    harness.step();
    harness.step();
    assert!(prompt_shown(&harness), "a running turn asks before closing");
    assert!(harness.state().app().is_running);
    assert!(!cancel.load(Ordering::Relaxed), "nothing cancelled yet");

    // A second close request while it is shown keeps one dialog.
    request_close(&mut harness);
    harness.step();
    assert!(commands(&harness).contains(&egui::ViewportCommand::CancelClose));
    harness.get_by_role_and_label(Role::Dialog, QUIT_CONFIRM_TITLE);

    // Cancel keeps the window and the turn.
    harness.get_by_label(QUIT_CANCEL).click();
    harness.step();
    harness.step();
    assert!(!prompt_shown(&harness));
    assert!(harness.state().app().is_running);
    assert!(!cancel.load(Ordering::Relaxed));
    assert!(!commands(&harness).contains(&egui::ViewportCommand::Close));

    // Asked again and confirmed: the quit path runs (the turn is cancelled)
    // and the window is closed.
    request_close(&mut harness);
    harness.step();
    harness.step();
    harness.get_by_label(QUIT_ACTION).click();
    harness.step();
    // The click quits in the frame's drawing half; the next frame's logic
    // runs the exit steps and closes the window.
    harness.step();
    assert!(!harness.state().app().is_running, "confirming quits");
    assert!(
        cancel.load(Ordering::Relaxed),
        "the running turn is cancelled"
    );
    assert!(commands(&harness).contains(&egui::ViewportCommand::Close));

    // The close that follows goes through without asking again.
    request_close(&mut harness);
    harness.step();
    assert!(!commands(&harness).contains(&egui::ViewportCommand::CancelClose));
    assert!(!prompt_shown(&harness));
}

#[test]
fn test_confirmed_quit_with_a_held_mcp_lock_returns_within_the_bound() {
    // A turn inside an MCP tool call holds the client's read lock until the
    // call ends (up to 120 s); the quit's MCP shutdown needs the write lock.
    let client = Arc::new(tokio::sync::RwLock::new(
        codemason_agent::mcp::McpClient::new(),
    ));
    let tool_call = client.try_read().expect("the tool call's read lock");
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancel);
    let shared = Arc::clone(&client);
    let (_runtime, mut harness) = rig(move |app| {
        app.session.is_processing = true;
        app.session.cancel_flag = Some(flag);
        assert!(app.session_processor.mcp_client.set(shared).is_ok());
    });
    let bound = Duration::from_millis(50);
    harness.state_mut().set_quit_mcp_timeout(bound);
    harness.run();

    request_close(&mut harness);
    harness.step();
    harness.step();
    harness.get_by_label(QUIT_ACTION).click();
    let confirmed = Instant::now();
    harness.step();
    harness.step();

    assert!(!harness.state().app().is_running, "confirming quits");
    assert!(
        cancel.load(Ordering::Relaxed),
        "the session's exit step ran"
    );
    assert!(commands(&harness).contains(&egui::ViewportCommand::Close));
    // Generous next to the 50 ms bound, far below the 120 s the lock is held.
    let took = confirmed.elapsed();
    assert!(took < Duration::from_secs(2), "the quit took {took:?}");
    drop(tool_call);
}

#[test]
fn test_close_request_with_idle_sessions_asks_then_quits() {
    let dir = scratch("idle");
    let history = dir.join("history");
    let path = history.clone();
    let (_runtime, mut harness) = rig(move |app| {
        // A typed line whose debounced flush has not run yet.
        app.history_file_path = Some(path);
        app.input_history = vec!["typed before closing".to_string()];
        app.history_dirty = true;
        app.history_save_deadline =
            Some(std::time::Instant::now() + std::time::Duration::from_hours(1));
    });
    harness.run();

    // No turn runs, but the close still ends the process, so it still asks.
    request_close(&mut harness);
    harness.step();
    assert!(
        commands(&harness).contains(&egui::ViewportCommand::CancelClose),
        "the close is held while the dialog asks"
    );
    harness.step();
    assert!(prompt_shown(&harness), "an idle close asks too");
    assert!(harness.state().app().is_running, "nothing quits unanswered");

    // Cancel keeps the app and its unsaved history pending.
    harness.get_by_label(QUIT_CANCEL).click();
    harness.step();
    harness.step();
    assert!(!prompt_shown(&harness));
    assert!(harness.state().app().is_running);
    assert!(!history.exists(), "a cancelled quit saved nothing");

    // A second close asks again, and Quit saves the history and closes.
    request_close(&mut harness);
    harness.step();
    harness.step();
    assert!(prompt_shown(&harness), "a cancelled close can be repeated");
    harness.get_by_label(QUIT_ACTION).click();
    harness.step();
    harness.step();
    assert!(!harness.state().app().is_running, "the confirmation quits");
    assert!(commands(&harness).contains(&egui::ViewportCommand::Close));
    let saved = std::fs::read_to_string(&history).expect("history saved on quit");
    assert!(saved.contains("typed before closing"), "got {saved:?}");
}

#[test]
fn test_shutdown_signal_flag_runs_the_quit_path() {
    let dir = scratch("signal");
    let history = dir.join("history");
    let path = history.clone();
    let signal = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&signal);
    let (_runtime, mut harness) = rig_with(
        move |app| {
            // A typed line whose debounced flush has not run yet.
            app.history_file_path = Some(path);
            app.input_history = vec!["typed before the signal".to_string()];
            app.history_dirty = true;
            app.history_save_deadline =
                Some(std::time::Instant::now() + std::time::Duration::from_hours(1));
        },
        move |shell| shell.with_shutdown_signal(flag),
    );
    harness.run();
    assert!(harness.state().app().is_running);

    // What the Ctrl+C / SIGTERM task does when the signal arrives.
    signal.store(true, Ordering::Relaxed);
    harness.step();

    assert!(
        !harness.state().app().is_running,
        "the signal quits the app"
    );
    assert!(commands(&harness).contains(&egui::ViewportCommand::Close));
    let saved = std::fs::read_to_string(&history).expect("history saved on quit");
    assert!(saved.contains("typed before the signal"), "got {saved:?}");
}

#[test]
fn test_app_on_exit_runs_the_quit_path_and_saves_history() {
    let dir = scratch("on-exit");
    let history = dir.join("history");
    let path = history.clone();
    let (_runtime, mut harness) = rig(move |app| {
        app.history_file_path = Some(path);
        app.input_history = vec!["typed before on_exit".to_string()];
        app.history_dirty = true;
        app.history_save_deadline =
            Some(std::time::Instant::now() + std::time::Duration::from_hours(1));
    });
    harness.run();
    assert!(harness.state().app().is_running);

    eframe::App::on_exit(harness.state_mut());

    assert!(
        !harness.state().app().is_running,
        "the eframe exit path quits the app"
    );
    let saved = std::fs::read_to_string(&history).expect("history saved on exit");
    assert!(saved.contains("typed before on_exit"), "got {saved:?}");
}

#[cfg(unix)]
#[test]
fn test_shutdown_signal_task_sets_its_flag_for_sigint_and_sigterm() {
    use codemason_gui::signal::spawn_shutdown_signal_task;
    use std::process::Command;

    fn send(signal: &str) {
        let status = Command::new("sh")
            .arg("-c")
            .arg(format!("kill -{signal} {}", std::process::id()))
            .status()
            .expect("kill runs");
        assert!(status.success(), "kill -{signal} delivered");
    }

    fn wait_set(flag: &AtomicBool) -> bool {
        for _ in 0..500 {
            if flag.load(Ordering::Relaxed) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        false
    }

    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let (sigint_flag, sigint_task) = {
        let _enter = runtime.enter();
        spawn_shutdown_signal_task(egui::Context::default())
    };
    // Let the spawned task install its handlers before the signal arrives.
    std::thread::sleep(std::time::Duration::from_millis(300));
    send("INT");
    assert!(
        wait_set(&sigint_flag),
        "SIGINT must set the shutdown flag the task returned"
    );
    runtime.block_on(sigint_task).expect("SIGINT task finishes");

    let (sigterm_flag, sigterm_task) = {
        let _enter = runtime.enter();
        spawn_shutdown_signal_task(egui::Context::default())
    };
    std::thread::sleep(std::time::Duration::from_millis(300));
    send("TERM");
    assert!(
        wait_set(&sigterm_flag),
        "SIGTERM must set the shutdown flag the task returned"
    );
    runtime
        .block_on(sigterm_task)
        .expect("SIGTERM task finishes");
}

#[test]
fn test_quit_command_asks_then_closes() {
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancel);
    let (runtime, mut harness) = rig(move |app| {
        app.session.is_processing = true;
        app.session.cancel_flag = Some(flag);
    });
    harness.run();

    // `/quit` asks by the same dialog as Ctrl+C then Ctrl+D and the close.
    runtime.block_on(harness.state_mut().app_mut().execute_slash_command("/quit"));
    harness.step();
    harness.step();
    assert!(prompt_shown(&harness), "/quit must ask before quitting");
    assert!(harness.state().app().is_running, "nothing stops yet");
    assert!(!cancel.load(Ordering::Relaxed), "the turn is untouched");
    assert!(!commands(&harness).contains(&egui::ViewportCommand::Close));

    // Confirming quits: the turn is cancelled and the window closes.
    harness.get_by_label(QUIT_ACTION).click();
    harness.step();
    harness.step();
    assert!(!harness.state().app().is_running, "confirming quits");
    assert!(
        cancel.load(Ordering::Relaxed),
        "the quit path cancels the turn"
    );
    assert!(commands(&harness).contains(&egui::ViewportCommand::Close));

    // eframe turns the Close into a close request: no dialog, no cancel.
    request_close(&mut harness);
    harness.step();
    harness.step();
    assert!(!prompt_shown(&harness));
    assert!(!commands(&harness).contains(&egui::ViewportCommand::CancelClose));
}

#[test]
fn test_quit_command_can_be_cancelled() {
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancel);
    let (runtime, mut harness) = rig(move |app| {
        app.session.is_processing = true;
        app.session.cancel_flag = Some(flag);
    });
    harness.run();

    runtime.block_on(harness.state_mut().app_mut().execute_slash_command("/exit"));
    harness.step();
    harness.step();
    assert!(prompt_shown(&harness), "/exit must ask before quitting");

    harness.get_by_label(QUIT_CANCEL).click();
    harness.step();
    harness.step();
    assert!(!prompt_shown(&harness), "Cancel dismisses the dialog");
    assert!(harness.state().app().is_running, "the app keeps running");
    assert!(!cancel.load(Ordering::Relaxed), "the turn keeps running");
    assert!(!commands(&harness).contains(&egui::ViewportCommand::Close));
}

/// The viewport the saved geometry at `path` opens the window with.
fn opened_with(path: &std::path::Path) -> egui::ViewportBuilder {
    WindowGeometry::open(path).viewport(egui::ViewportBuilder::default())
}

/// The window state eframe reports for a normal (not maximized) window with
/// its outer top-left at `pos` and an inner size of `size`, in points on a
/// monitor of scale `scale`.
fn normal_info(pos: [f32; 2], size: [f32; 2], scale: f32) -> egui::ViewportInfo {
    egui::ViewportInfo {
        native_pixels_per_point: Some(scale),
        outer_rect: Some(egui::Rect::from_min_size(
            egui::pos2(pos[0], pos[1]),
            egui::vec2(size[0], size[1] + 30.0),
        )),
        inner_rect: Some(egui::Rect::from_min_size(
            egui::pos2(pos[0], pos[1] + 30.0),
            egui::vec2(size[0], size[1]),
        )),
        maximized: Some(false),
        minimized: Some(false),
        fullscreen: Some(false),
        ..egui::ViewportInfo::default()
    }
}

#[test]
fn test_first_launch_opens_maximized() {
    let path = scratch("first").join("gui-window.json");
    let viewport = opened_with(&path);
    assert_eq!(viewport.maximized, Some(true), "no saved geometry yet");
}

#[test]
fn test_window_rect_roundtrips() {
    let path = scratch("roundtrip").join("gui-window.json");
    let mut geometry = WindowGeometry::open(&path);
    geometry.record(&normal_info([120.0, 80.0], [900.0, 640.0], 2.0), 1.0);
    geometry.save();

    let viewport = opened_with(&path);
    assert_ne!(viewport.maximized, Some(true), "the user left it normal");
    assert_eq!(viewport.inner_size, Some(egui::vec2(900.0, 640.0)));
    assert_eq!(viewport.position, Some(egui::pos2(120.0, 80.0)));
}

#[test]
fn test_interface_scale_roundtrips() {
    let path = scratch("zoom").join("gui-window.json");
    assert_eq!(
        WindowGeometry::open(&path).saved_zoom(),
        1.0,
        "a first launch opens at 100%"
    );

    // The slider sets egui's zoom factor; the geometry records it.
    let mut geometry = WindowGeometry::open(&path);
    geometry.record(&normal_info([120.0, 80.0], [900.0, 640.0], 1.0), 1.5);
    geometry.save();
    assert_eq!(WindowGeometry::open(&path).saved_zoom(), 1.5);

    // The rect is saved in points at zoom 1 (`inner points * zoom`), so a
    // 150% session records 1350x960 and reopens at the same physical size
    // rather than shrinking a little on every launch.
    assert_eq!(
        opened_with(&path).inner_size,
        Some(egui::vec2(1350.0, 960.0))
    );
}

#[test]
fn test_interface_scale_survives_a_maximized_window() {
    let path = scratch("zoom-maximized").join("gui-window.json");
    let mut geometry = WindowGeometry::open(&path);
    geometry.record(&normal_info([50.0, 40.0], [800.0, 600.0], 1.0), 0.8);
    let mut maximized = normal_info([0.0, 0.0], [1920.0, 1050.0], 1.0);
    maximized.maximized = Some(true);
    geometry.record(&maximized, 0.8);
    geometry.save();
    assert_eq!(
        WindowGeometry::open(&path).saved_zoom(),
        0.8,
        "the scale is the user's setting, not part of the restored rect"
    );
}

#[test]
fn test_interface_scale_outside_the_range_falls_back() {
    let path = scratch("zoom-clamped").join("gui-window.json");
    std::fs::write(
        &path,
        r#"{"schema_version":1,"windows":{"main":{"normal":{"pos":[0,0],"size":[800,600]},"zoom":40.0}}}"#,
    )
    .expect("write geometry");
    let zoom = WindowGeometry::open(&path).saved_zoom();
    assert!(
        (codemason_gui::platform::window::ZOOM_MIN..=codemason_gui::platform::window::ZOOM_MAX)
            .contains(&zoom),
        "a saved zoom outside the range is clamped: {zoom}"
    );
}

#[test]
fn test_saved_maximized_window_reopens_maximized() {
    let path = scratch("maximized").join("gui-window.json");
    let mut geometry = WindowGeometry::open(&path);
    geometry.record(&normal_info([50.0, 40.0], [800.0, 600.0], 1.0), 1.0);
    let mut maximized = normal_info([0.0, 0.0], [1920.0, 1050.0], 1.0);
    maximized.maximized = Some(true);
    geometry.record(&maximized, 1.0);
    geometry.save();

    let viewport = opened_with(&path);
    assert_eq!(viewport.maximized, Some(true));
    // Un-maximizing goes back to the last normal rect.
    assert_eq!(viewport.inner_size, Some(egui::vec2(800.0, 600.0)));
}

#[test]
fn test_corrupt_window_file_falls_back_to_maximized() {
    let dir = scratch("corrupt");
    let path = dir.join("gui-window.json");
    std::fs::write(&path, "{ this is not json").expect("write corrupt file");
    assert_eq!(opened_with(&path).maximized, Some(true));

    // A file that parses but holds no usable size falls back too.
    std::fs::write(
        &path,
        r#"{"schema_version":1,"windows":{"main":{"normal":{"pos":[0,0],"size":[0,-5]}}}}"#,
    )
    .expect("write bad size");
    assert_eq!(opened_with(&path).maximized, Some(true));
}

#[test]
fn test_off_screen_window_falls_back_to_maximized() {
    let path = scratch("offscreen").join("gui-window.json");
    let mut geometry = WindowGeometry::open(&path);
    geometry.record(&normal_info([9000.0, 7000.0], [800.0, 600.0], 1.0), 1.0);
    geometry.save();

    let monitors = [Monitor::new(
        MonitorKey::new("DP-1", [1920, 1080]),
        [0, 0],
        [1920, 1080],
        1.0,
    )];
    let reopened = WindowGeometry::open(&path);
    assert!(
        reopened.off_screen(&monitors),
        "no monitor shows its title bar"
    );

    let mut on_screen = WindowGeometry::open(&path);
    on_screen.record(&normal_info([100.0, 100.0], [800.0, 600.0], 1.0), 1.0);
    assert!(!on_screen.off_screen(&monitors));
}

#[test]
fn test_shell_saves_the_window_rect_on_close() {
    let path = scratch("shell-close").join("gui-window.json");
    let geometry = WindowGeometry::open(&path);
    let (_runtime, mut harness) = rig_with(|_| {}, |shell| shell.with_window_geometry(geometry));
    // The window as eframe reports it: normal, at (64, 48), 1000x700.
    harness.input_mut().viewports.insert(
        egui::ViewportId::ROOT,
        normal_info([64.0, 48.0], [1000.0, 700.0], 1.0),
    );
    harness.step();

    // The close asks first now, so the geometry is written when the dialog's
    // own `Quit` answers it.
    request_close(&mut harness);
    harness.step();
    harness.step();
    harness.get_by_label(QUIT_ACTION).click();
    harness.step();
    harness.step();
    assert!(!harness.state().app().is_running);

    let viewport = opened_with(&path);
    assert_ne!(viewport.maximized, Some(true));
    assert_eq!(viewport.inner_size, Some(egui::vec2(1000.0, 700.0)));
    assert_eq!(viewport.position, Some(egui::pos2(64.0, 48.0)));
}

/// Collects formatted log lines, to count the warnings a test triggers.
#[derive(Clone, Default)]
struct LogLines(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for LogLines {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("log lines").extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn test_persistent_geometry_write_error_warns_once() {
    // Opened with no file (a first launch), then a directory takes the
    // file's place: every atomic write's rename onto it fails.
    let path = scratch("write-error").join("gui-window.json");
    let geometry = WindowGeometry::open(&path);
    std::fs::create_dir(&path).expect("directory in the file's place");
    let (_runtime, mut harness) = rig_with(|_| {}, |shell| shell.with_window_geometry(geometry));
    let lines = LogLines::default();
    let writer = lines.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        // A settled window, frame after frame: each stable frame retries.
        harness.input_mut().viewports.insert(
            egui::ViewportId::ROOT,
            normal_info([64.0, 48.0], [1000.0, 700.0], 1.0),
        );
        for _ in 0..5 {
            harness.step();
        }
        // Moved and settled again: still failing, still quiet.
        harness.input_mut().viewports.insert(
            egui::ViewportId::ROOT,
            normal_info([80.0, 48.0], [900.0, 700.0], 1.0),
        );
        for _ in 0..5 {
            harness.step();
        }
    });
    let text = String::from_utf8(lines.0.lock().expect("log lines").clone()).expect("utf-8");
    assert_eq!(
        text.matches("cannot save the window geometry").count(),
        1,
        "one warning for a persistent error, got:\n{text}"
    );
}

#[test]
fn test_window_has_a_minimum_size() {
    let path = scratch("min_first").join("gui-window.json");
    let viewport = opened_with(&path);
    assert_eq!(
        viewport.min_inner_size,
        Some(egui::vec2(MIN_SIZE[0], MIN_SIZE[1]))
    );
}

#[test]
fn test_window_small_saved_size_reopens_at_the_minimum() {
    let path = scratch("min_saved").join("gui-window.json");
    let mut geometry = WindowGeometry::open(&path);
    geometry.record(&normal_info([10.0, 10.0], [200.0, 150.0], 1.0), 1.0);
    geometry.save();

    let viewport = opened_with(&path);
    let size = viewport.inner_size.expect("a saved size");
    assert!(
        size.x >= MIN_SIZE[0] && size.y >= MIN_SIZE[1],
        "saved 200x150 reopened at {size:?}"
    );
}
