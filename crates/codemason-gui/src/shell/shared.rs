//! The [`Shell`] of the program, as every window reaches it.
//!
//! A panel window draws by itself (an egui deferred viewport), so eframe calls
//! back into it without the shell at hand. It must not depend on the main window:
//! a desktop can stop drawing that one, as GNOME does while it is minimized, and
//! what is drawn in its pass stands still with it.
//!
//! Dependencies: `eframe` (the main window's callbacks), `egui` (the viewports)
//! and [`crate::panel_windows`] for their ids.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use super::Shell;
use crate::display_loss;
use crate::panel_windows::{WindowKey, viewport_id};

thread_local! {
    /// The shell that the panel windows of this thread show. Their callbacks must
    /// be `Send`, which a shell is not; all windows are drawn on one thread.
    static SHOWN: RefCell<Weak<RefCell<Shell>>> = const { RefCell::new(Weak::new()) };
}

/// Dropped before the shell: what it does while it is dropped is the app's own code.
#[derive(Debug)]
struct DropBegins;

impl Drop for DropBegins {
    fn drop(&mut self) {
        display_loss::begin_app_code();
    }
}

/// Dropped after the shell.
#[derive(Debug)]
struct DropEnds;

impl Drop for DropEnds {
    fn drop(&mut self) {
        display_loss::end_app_code();
    }
}

/// The shell with its panel windows: what eframe runs.
#[derive(Debug)]
pub struct SharedShell {
    /// First, as fields are dropped in their order.
    _drop_begins: DropBegins,
    shell: Rc<RefCell<Shell>>,
    _drop_ends: DropEnds,
    /// How many events eframe keeps for the next frame of the main window, because
    /// the desktop does not draw it.
    kept: usize,
    /// Those that eframe has given to a panel window instead.
    misled: Vec<egui::Event>,
}

impl SharedShell {
    /// Share `shell` with the panel windows of this thread.
    ///
    /// # Arguments
    ///
    /// * `shell` - the shell of the program. A thread shows one at a time.
    ///
    /// # Returns
    ///
    /// The shell to give to eframe.
    #[must_use]
    pub fn new(shell: Shell) -> Self {
        let shell = Rc::new(RefCell::new(shell));
        SHOWN.set(Rc::downgrade(&shell));
        Self {
            _drop_begins: DropBegins,
            shell,
            _drop_ends: DropEnds,
            kept: 0,
            misled: Vec::new(),
        }
    }

    /// The shell itself, for tests between two frames.
    ///
    /// # Returns
    ///
    /// The cell that the windows borrow it from while they are drawn.
    #[doc(hidden)]
    #[must_use]
    pub fn shell(&self) -> &RefCell<Shell> {
        &self.shell
    }

    /// The shell, for what may outlive the window.
    ///
    /// # Returns
    ///
    /// A reference that does not keep it alive.
    #[must_use]
    pub fn downgrade(&self) -> Weak<RefCell<Shell>> {
        Rc::downgrade(&self.shell)
    }

    /// Run one whole frame of the main window, as [`Shell::update`], and open the
    /// panel windows, for harnesses that drive only a `Ui`.
    ///
    /// # Arguments
    ///
    /// * `ui` - the root ui of the main window.
    #[doc(hidden)]
    pub fn update(&self, ui: &mut egui::Ui) {
        with(&self.shell, |shell| shell.update(ui));
        self.open_windows(ui.ctx());
    }

    /// Tell egui which panel windows there are. It closes the others.
    fn open_windows(&self, ctx: &egui::Context) {
        let windows = with(&self.shell, |shell| shell.panel_windows(ctx)).unwrap_or_default();
        // The shell is free again: a backend with only one window calls back now.
        for (key, builder) in windows {
            ctx.show_viewport_deferred(viewport_id(&key), builder, move |ui, _| {
                draw_window(ui, &key);
            });
        }
    }
}

/// Run `f` on the shell, unless a frame of another window is using it.
fn with<R>(shell: &RefCell<Shell>, f: impl FnOnce(&mut Shell) -> R) -> Option<R> {
    let _app = display_loss::app_code();
    match shell.try_borrow_mut() {
        Ok(mut shell) => Some(f(&mut shell)),
        Err(err) => {
            tracing::warn!(%err, "a window was drawn inside another one");
            None
        }
    }
}

/// Draw the window of `key`, called by egui.
fn draw_window(ui: &mut egui::Ui, key: &WindowKey) {
    // None while the program ends.
    if let Some(shell) = SHOWN.with_borrow(Weak::upgrade) {
        with(&shell, |shell| shell.draw_window(ui, key));
    }
}

impl eframe::App for SharedShell {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        with(&self.shell, |shell| eframe::App::logic(shell, ctx, frame));
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.kept = 0;
        with(&self.shell, |shell| eframe::App::ui(shell, ui, frame));
        self.open_windows(ui.ctx());
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if raw_input.viewport_id == egui::ViewportId::ROOT {
            raw_input.events.splice(0..0, self.misled.drain(..));
            // The native menu is the main window's.
            with(&self.shell, |shell| shell.raw_input_hook(ctx, raw_input));
            self.kept = raw_input.events.len();
        } else {
            // eframe has one place for the events that no frame has seen, and puts
            // them before those of the window that is drawn next, whichever it is.
            // What was typed in the main window must not act in another one.
            let kept = std::mem::take(&mut self.kept).min(raw_input.events.len());
            self.misled.extend(raw_input.events.drain(..kept));
        }
    }

    fn on_exit(&mut self) {
        with(&self.shell, eframe::App::on_exit);
    }
}
