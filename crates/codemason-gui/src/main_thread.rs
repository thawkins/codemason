//! Handoff of a built GUI session to the process main thread.
//!
//! eframe must own the process main thread (macOS winit refuses any other
//! thread), but `cdmn` runs its tokio runtime and startup work on a
//! dedicated `codemason-main` thread. The two meet here:
//!
//! - the binary creates a [`main_thread_channel`] before spawning its
//!   program thread, keeps the [`MainThreadHost`] on the main thread and
//!   hands the [`GuiLauncher`] to the program thread;
//! - [`crate::run_gui`] builds the `App` on the runtime thread and sends it,
//!   with the event and log receivers and a runtime [`Handle`], through
//!   [`GuiLauncher::launch`], then awaits the window's result;
//! - [`MainThreadHost::serve`] runs each received [`GuiLaunch`] in an eframe
//!   window and returns once every launcher is dropped (the program thread
//!   finished), so the main thread can join it without hanging.
//!
//! Dependencies: `std::sync::mpsc` for the handoff, a `tokio` oneshot for the
//! result, and `eframe` for the window.

use std::sync::{Arc, Mutex, PoisonError, mpsc};

use codemason_agent::event::Event;
use codemason_app_core::app::App;
use codemason_app_core::log_channel::TuiLogReceiver;
use tokio::runtime::Handle;
use tokio::sync::oneshot;

use craft_window::restore::{Monitor, MonitorKey};

use crate::display_loss::{self, Launch, Watch};
use crate::platform::window::{self, WindowGeometry};
use crate::{GuiLaunchError, SharedShell, Shell, bridge, dock, keys, signal};

/// Window title, shown in the title bar and in the desktop's window list.
const APP_NAME: &str = "codemason";

/// The window's application id, and so the name of the desktop entry that
/// launches it: `cdmn.desktop`.
///
/// A dock, a taskbar and the desktop's window list match a window to a
/// `.desktop` file by this id - the window belongs to the launcher whose file
/// name is `<id>.desktop` and whose `StartupWMClass` is `<id>`. A window whose
/// id matches no entry is listed under no launcher at all (GNOME's dash, for
/// one, shows no running dot and no icon for it) and can only be reached with
/// Alt+Tab, so this must stay equal to the file name and `StartupWMClass` of
/// `scripts/cdmn.desktop`. It is deliberately not `APP_NAME`: the id is an
/// identity, the title is what a person reads.
pub const APP_ID: &str = "cdmn";

/// The viewport `run_window` opens: the window's title and its application
/// id.
///
/// eframe copies [`APP_ID`] into the window's Wayland `app_id`, which winit
/// applies when it creates the window and which cannot be changed afterwards,
/// so it has to be set here rather than once the window exists.
///
/// # Returns
///
/// The default viewport builder with its title and app id set.
#[must_use]
pub fn window_viewport() -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_app_id(APP_ID)
}

/// Everything the main thread needs to show one GUI session.
pub struct GuiLaunch {
    /// The application state, built on the runtime thread.
    pub app: App,
    /// The agent event-bus receiver the bridge drains, subscribed before
    /// the App's startup ran so the events it published are queued.
    pub events: tokio::sync::broadcast::Receiver<Event>,
    /// Tracing records for the log panel.
    pub logs: TuiLogReceiver,
    /// The runtime that drives agent work and `App::handle_event`.
    pub runtime: Handle,
}

impl std::fmt::Debug for GuiLaunch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GuiLaunch").finish_non_exhaustive()
    }
}

/// A launch plus the channel its window result goes back on.
pub(crate) type LaunchRequest = (GuiLaunch, oneshot::Sender<Result<(), GuiLaunchError>>);

/// Sending side of the handoff, held by the runtime thread.
#[derive(Debug, Clone)]
pub struct GuiLauncher {
    tx: mpsc::Sender<LaunchRequest>,
}

/// Receiving side of the handoff, held by the process main thread.
#[derive(Debug)]
pub struct MainThreadHost {
    rx: mpsc::Receiver<LaunchRequest>,
}

/// Create a connected launcher/host pair.
///
/// # Returns
///
/// The [`GuiLauncher`] for the runtime thread and the [`MainThreadHost`]
/// for the process main thread.
#[must_use]
pub fn main_thread_channel() -> (GuiLauncher, MainThreadHost) {
    let (tx, rx) = mpsc::channel();
    (GuiLauncher { tx }, MainThreadHost { rx })
}

impl GuiLauncher {
    /// Send `launch` to the main thread and wait until its window closes.
    ///
    /// # Arguments
    ///
    /// * `launch` - the built session to show.
    ///
    /// # Returns
    ///
    /// The window's result: `Ok(())` once it closed normally.
    ///
    /// # Errors
    ///
    /// Returns [`GuiLaunchError::Backend`] when the main-thread host is gone
    /// or dropped the request, or the error the window itself reported. After
    /// [`GuiLaunchError::DisplayLost`] the main thread only waits until every launcher
    /// is dropped, and then ends the process.
    pub async fn launch(&self, launch: GuiLaunch) -> Result<(), GuiLaunchError> {
        let (done_tx, done_rx) = oneshot::channel();
        self.tx
            .send((launch, done_tx))
            .map_err(|_| GuiLaunchError::Backend("main-thread GUI host is not running".into()))?;
        done_rx.await.map_err(|_| {
            GuiLaunchError::Backend("main-thread GUI host dropped the launch".into())
        })?
    }
}

impl MainThreadHost {
    /// Run every received launch in an eframe window on the calling thread,
    /// which must be the process main thread.
    ///
    /// Returns once every [`GuiLauncher`] is dropped. When no launch ever
    /// arrives (a non-GUI run) it simply waits for the program thread's
    /// launcher to drop.
    pub fn serve(self) {
        self.serve_watched(run_window);
    }

    /// Like [`Self::serve`], with `run` in place of the eframe window, which can be told
    /// to stand guard over the display.
    ///
    /// # Arguments
    ///
    /// * `run` - shows one launch and returns its result.
    #[doc(hidden)]
    pub fn serve_watched(
        self,
        mut run: impl FnMut(GuiLaunch, &Watch, &Launch) -> Result<(), GuiLaunchError>,
    ) {
        let host = Arc::new(Mutex::new(self.rx));
        loop {
            let request = host.lock().unwrap_or_else(PoisonError::into_inner).recv();
            let Ok((launch, done)) = request else { break };
            let channel = Launch::new(done, Arc::clone(&host));
            let watch = Watch::new();
            let result = run(launch, &watch, &channel).map_err(|err| {
                if watch.has_lost_display() {
                    GuiLaunchError::DisplayLost
                } else {
                    err
                }
            });
            channel.finish(result);
        }
    }

    /// Like [`Self::serve`], with `run` in place of the eframe window.
    ///
    /// # Arguments
    ///
    /// * `run` - shows one launch and returns its result.
    pub fn serve_with(self, mut run: impl FnMut(GuiLaunch) -> Result<(), GuiLaunchError>) {
        while let Ok((launch, done)) = self.rx.recv() {
            let result = run(launch);
            let _ = done.send(result); // INTENTIONAL: a dropped receiver means run_gui is gone
        }
    }
}

/// Show `launch` in an eframe window until the window closes. When the display is lost
/// before, `channel` gets the result and this may not return ([`display_loss`]).
fn run_window(launch: GuiLaunch, watch: &Watch, channel: &Launch) -> Result<(), GuiLaunchError> {
    let GuiLaunch {
        app,
        events,
        logs,
        runtime,
    } = launch;
    let mut bridge_task = None;
    let mut signal_task = None;
    // The saved geometry opens the window as the user left it (maximized
    // on first launch).
    let geometry = window::window_path().map_or_else(WindowGeometry::in_memory, |path| {
        WindowGeometry::open(&path)
    });
    // The interface scale is saved beside the rect, so a zoom the user set
    // (the status bar's slider, Ctrl+Plus / Ctrl+Minus) is restored before the
    // first frame: the window is created at that zoom and every size is
    // computed in its points.
    let saved_zoom = geometry.saved_zoom();
    // Who draws the window frame, decided once: the app's title strip is
    // the title bar where the desktop allows it ([`crate::title_bar`]).
    let frame = crate::title_bar::decide_frame().frame;
    let viewport = geometry.viewport(window_viewport());
    let native_options = eframe::NativeOptions {
        viewport: craft_window::policy::apply(viewport, &frame),
        ..Default::default()
    };
    // The whole window runs inside the runtime context: the creator, every
    // eframe callback and the drop of the App when the window closes may
    // call App code that spawns on the runtime (the shell also enters it per
    // frame, for harnesses that drive it without this host).
    let host_context = runtime.enter();
    let result = eframe::run_native(
        APP_NAME,
        native_options,
        Box::new(|cc| {
            let _app = display_loss::app_code();
            // A GPU device error (a swapchain acquire that ran out of
            // memory) must drop the frame, not panic: without this
            // handler wgpu's default one takes the whole window down.
            if let Some(render_state) = cc.wgpu_render_state.as_ref() {
                crate::gpu::install_error_handler(render_state);
            }
            // The saved interface scale, before any frame is drawn, so the
            // first layout is already at the user's zoom.
            cc.egui_ctx.set_zoom_factor(saved_zoom);
            // Bundled block/status glyphs and a bold face, then installed
            // system fonts for CJK and every other script.
            crate::fonts::install(&cc.egui_ctx, craft_ui::fonts::SystemFonts::AfterCraft);
            // `file://` image loading, for the transcript's image thumbnails.
            egui_extras::install_image_loaders(&cc.egui_ctx);
            let (event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel::<Event>();
            let _enter = runtime.enter();
            // The bridge adds broadcast lags to the App's counter, so the
            // Agents panel reconcile repairs dropped subagent events.
            bridge_task = Some(bridge::spawn_event_bridge(
                events,
                cc.egui_ctx.clone(),
                event_tx,
                std::sync::Arc::clone(&app.tui_event_lag),
            ));
            // Ctrl+C / SIGTERM quit through the normal quit path.
            let (shutdown, task) = signal::spawn_shutdown_signal_task(cc.egui_ctx.clone());
            signal_task = Some(task);
            // Monitors are known only now that the window exists: a saved
            // rect no monitor shows opens maximized instead.
            if let Some(window) = cc.winit_window() {
                let monitors: Vec<Monitor> = window
                    .available_monitors()
                    .map(|m| {
                        let size = m.size();
                        let pos = m.position();
                        Monitor::new(
                            MonitorKey::new(
                                m.name().unwrap_or_default(),
                                [size.width, size.height],
                            ),
                            [pos.x, pos.y],
                            [size.width, size.height],
                            m.scale_factor() as f32,
                        )
                    })
                    .collect();
                if geometry.off_screen(&monitors) {
                    cc.egui_ctx
                        .send_viewport_cmd(egui::ViewportCommand::Maximized(true));
                }
            }
            let mut shell = Shell::new(app)
                .with_title_bar(frame.clone())
                .with_sources(event_rx, logs, runtime.clone())
                .with_window_geometry(geometry)
                .with_force_exit()
                .with_shutdown_signal(shutdown);
            if let Some(path) = dock::layout_path() {
                shell = shell.with_layout_file(path);
            }
            if let Some(path) = crate::ribbon::ribbon_path() {
                shell = shell.with_ribbon_file(path);
            }
            let platform = craft_keymap::egui::platform(&cc.egui_ctx);
            let (keymap, mut key_warnings) = match keys::keys_path() {
                Some(path) => keys::load_keymap(platform, &path),
                None => (keys::default_keymap(platform), Vec::new()),
            };
            let leader_bindings = match keys::keys_path() {
                Some(path) => {
                    let (bindings, warnings) = keys::load_leader_bindings(&path);
                    key_warnings.extend(warnings);
                    bindings
                }
                None => std::collections::BTreeMap::new(),
            };
            for warning in key_warnings {
                shell
                    .app_mut()
                    .push_log(codemason_app_core::app::LogLevel::Warn, warning, None);
            }
            // The macOS menu bar (About, Quit asking first, the panel
            // toggles); nothing elsewhere.
            #[cfg(target_os = "macos")]
            if let Some(native) = crate::platform::menu::install(&cc.egui_ctx, &keymap) {
                shell = shell.with_native_menu(native, &keymap);
            }
            shell = shell
                .with_keymap(keymap)
                .with_leader_bindings(leader_bindings);
            let shell = SharedShell::new(shell);
            watch.arm(shell.downgrade(), channel.clone(), is_x11(cc));
            Ok(Box::new(shell))
        }),
    );
    drop(host_context);
    if let Some(task) = bridge_task {
        task.abort();
    }
    if let Some(task) = signal_task {
        task.abort();
    }
    result.map_err(|e| GuiLaunchError::Backend(e.to_string()))
}

/// Whether the window that `cc` creates is one of an X server.
fn is_x11(cc: &eframe::CreationContext<'_>) -> bool {
    use eframe::wgpu::rwh::{HasDisplayHandle, RawDisplayHandle};
    cc.display_handle().is_ok_and(|display| {
        matches!(
            display.as_raw(),
            RawDisplayHandle::Xlib(_) | RawDisplayHandle::Xcb(_)
        )
    })
}
