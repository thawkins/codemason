//! The panels that are shown in windows of their own.
//!
//! [`PanelWindows`] is the list of them, with what each needs to open: its id,
//! its size and the place where it opens. The shell draws them
//! (`crate::shell`), each in the main window's pass, and keeps the pane out of
//! the dock meanwhile.
//!
//! Dependencies: `egui` (viewports), `craft-window` (who draws the frame),
//! [`crate::dock`] for the panes and [`crate::main_thread`] for the
//! application id.

use std::time::Duration;

use craft_window::policy::Frame;
use egui::{Pos2, Vec2, ViewportBuilder, ViewportCommand, ViewportId};

use crate::dock::PaneId;
use crate::main_thread::window_viewport;

/// Said over a window while a dialog of the main one waits for an answer.
pub const WAITING: &str = "Waiting for an answer in the main window";

/// The first size of a window with a workflow or a diff, in points.
const LARGE: Vec2 = Vec2::new(900.0, 700.0);

/// The first size of the other windows, in points.
const SMALL: Vec2 = Vec2::new(480.0, 640.0);

/// The least size of a window, in points.
const LEAST: Vec2 = Vec2::new(320.0, 240.0);

/// How long a window has to get the focus, in seconds, before it asks for
/// attention instead. Not every desktop lets a program give a window the focus.
const FOCUS_WAIT: f64 = 0.3;

/// How far a window opens from the corner of the main one, in points.
const BESIDE: Vec2 = Vec2::new(40.0, 40.0);

/// The request to show a pane in a window of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TearOff {
    /// The pane.
    pub pane: PaneId,
    /// Where the pointer let go of its tab, in the main window's points.
    pub pointer: Option<Pos2>,
}

/// One open window.
#[derive(Debug, Clone, Copy)]
struct PanelWindow {
    pane: PaneId,
    /// Where it opens on the screen; `None` leaves that to the desktop. Never
    /// changed, because the window would move there again.
    position: Option<Pos2>,
}

/// A window that was asked to come to the front, or that only calls for attention.
#[derive(Debug, Clone, Copy)]
struct Raised {
    window: ViewportId,
    /// When it is looked whether it has the focus, in egui's time.
    check_at: f64,
}

/// The open windows, in the order in which they were opened.
#[derive(Debug, Default)]
pub struct PanelWindows {
    windows: Vec<PanelWindow>,
    /// The windows that may still get the focus, the main one included.
    raised: Vec<Raised>,
}

impl PanelWindows {
    /// Whether `pane` has a window.
    ///
    /// # Arguments
    ///
    /// * `pane` - the pane in question.
    #[must_use]
    pub fn contains(&self, pane: PaneId) -> bool {
        self.windows.iter().any(|window| window.pane == pane)
    }

    /// Open a window, or raise it when it is open.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the context that all windows share.
    /// * `tear` - the pane, and where the window opens.
    pub fn open(&mut self, ctx: &egui::Context, tear: TearOff) {
        let TearOff { pane, pointer } = tear;
        if self.contains(pane) {
            self.raise(ctx, pane);
            return;
        }
        let position = ctx.input_for(ViewportId::ROOT, |i| {
            let main = i.viewport();
            let at_pointer = main
                .inner_rect
                .zip(pointer)
                .map(|(main, pointer)| main.min + pointer.to_vec2());
            at_pointer.or_else(|| main.outer_rect.map(|main| main.min + BESIDE))
        });
        self.windows.push(PanelWindow { pane, position });
    }

    /// Bring the window of `pane` to the front, if it has one.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the context that all windows share.
    /// * `pane` - the pane.
    pub fn raise(&mut self, ctx: &egui::Context, pane: PaneId) {
        if self.contains(pane) {
            self.raise_window(ctx, viewport_id(pane));
        }
    }

    /// Let the window of `pane` ask for attention, unless it has the focus. It
    /// does not come to the front, and stays minimized: nobody has asked for it.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the context that all windows share.
    /// * `pane` - the pane.
    pub fn call_for(&mut self, ctx: &egui::Context, pane: PaneId) {
        let window = viewport_id(pane);
        // One that may still get the focus asks by itself.
        if !self.contains(pane) || self.raised.iter().any(|raised| raised.window == window) {
            return;
        }
        let check_at = ctx.input_for(ViewportId::ROOT, |i| i.time);
        self.raised.push(Raised { window, check_at });
        ctx.request_repaint_of(ViewportId::ROOT);
    }

    /// Bring the main window to the front.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the context that all windows share.
    pub fn raise_main(&mut self, ctx: &egui::Context) {
        self.raise_window(ctx, ViewportId::ROOT);
    }

    /// Bring `window` to the front, and look later whether that has worked.
    fn raise_window(&mut self, ctx: &egui::Context, window: ViewportId) {
        ctx.send_viewport_cmd_to(window, ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd_to(window, ViewportCommand::Focus);
        let check_at = ctx.input_for(ViewportId::ROOT, |i| i.time) + FOCUS_WAIT;
        self.raised.retain(|raised| raised.window != window);
        self.raised.push(Raised { window, check_at });
        // All windows are drawn with the main one.
        ctx.request_repaint_of(ViewportId::ROOT);
    }

    /// Bring the main window to the front instead of the panel windows that may
    /// still get the focus, because a dialog waits there.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the context that all windows share.
    pub fn raise_main_instead(&mut self, ctx: &egui::Context) {
        let count = self.raised.len();
        self.raised
            .retain(|raised| raised.window == ViewportId::ROOT);
        if self.raised.len() < count {
            self.raise_main(ctx);
        }
    }

    /// Let the raised windows that did not get the focus ask for attention, once
    /// each. Call it in every frame.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the context of the main window.
    pub fn follow_raised(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        self.raised.retain(|raised| {
            let left = raised.check_at - now;
            if left > 0.0 {
                ctx.request_repaint_after(Duration::from_secs_f64(left));
                return true;
            }
            if !is_focused(ctx, raised.window) {
                let attention =
                    ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational);
                ctx.send_viewport_cmd_to(raised.window, attention);
            }
            false
        });
    }

    /// Whether a person is working in one of the windows, and not in the main one.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the context that all windows share.
    #[must_use]
    pub fn has_focus(&self, ctx: &egui::Context) -> bool {
        let mut windows = self.windows.iter();
        windows.any(|window| is_focused(ctx, viewport_id(window.pane)))
    }

    /// Forget the window of `pane`. It closes when it is not drawn any more.
    ///
    /// # Arguments
    ///
    /// * `pane` - the pane.
    pub fn remove(&mut self, pane: PaneId) {
        self.windows.retain(|window| window.pane != pane);
        let id = viewport_id(pane);
        self.raised.retain(|raised| raised.window != id);
    }

    /// The panes that have a window.
    ///
    /// # Returns
    ///
    /// The panes, in the order in which their windows were opened.
    #[must_use]
    pub fn panes(&self) -> Vec<PaneId> {
        self.windows.iter().map(|window| window.pane).collect()
    }

    /// What the window of `pane` is opened with. It must be the same in every
    /// frame, apart from the title: egui carries out what changes.
    ///
    /// # Arguments
    ///
    /// * `pane` - the pane.
    /// * `title` - the title of the window.
    /// * `frame` - who draws the window's frame, as for the main window.
    ///
    /// # Returns
    ///
    /// The builder, or `None` when the pane has no window.
    #[must_use]
    pub fn builder(&self, pane: PaneId, title: &str, frame: &Frame) -> Option<ViewportBuilder> {
        let window = self.windows.iter().find(|window| window.pane == pane)?;
        let size = if matches!(pane, PaneId::Workflow | PaneId::Diff) {
            LARGE
        } else {
            SMALL
        };
        let mut builder = window_viewport()
            .with_title(title)
            .with_inner_size(size)
            .with_min_inner_size(LEAST);
        if let Some(position) = window.position {
            builder = builder.with_position(position);
        }
        Some(craft_window::policy::apply(builder, frame))
    }
}

/// The id of the window of `pane`.
///
/// # Arguments
///
/// * `pane` - the pane.
///
/// # Returns
///
/// The same id every time the pane gets a window.
#[must_use]
pub fn viewport_id(pane: PaneId) -> ViewportId {
    ViewportId::from_hash_of(("codemason_panel_window", pane))
}

/// Whether `window` had the focus of the desktop when it was drawn last.
fn is_focused(ctx: &egui::Context, window: ViewportId) -> bool {
    ctx.input_for(window, |i| i.viewport().focused == Some(true))
}

/// Take the keyboard focus from the window being drawn if it has just opened.
/// egui forgets a closed window except for its focus, which would come back with
/// the next window of the same pane. Call it before anything reads the focus.
///
/// # Arguments
///
/// * `ctx` - the context, in the pass of the window.
pub fn forget_old_focus(ctx: &egui::Context) {
    // The window's own count, which starts again with it.
    let is_new = ctx.cumulative_pass_nr() == 0;
    if is_new && let Some(focused) = ctx.memory(|m| m.focused()) {
        ctx.memory_mut(|m| m.surrender_focus(focused));
    }
}

/// The number of the frame, for a record that is only good for a few frames.
///
/// All windows are drawn in the frames of the main one, so its count is good for
/// each of them. A window's own count begins at 0 again when the window is
/// closed and opened, and an old record would then look like a new one.
///
/// # Arguments
///
/// * `ctx` - the context, in the pass of any window.
///
/// # Returns
///
/// The count, which only grows.
pub(crate) fn frame_nr(ctx: &egui::Context) -> u64 {
    ctx.cumulative_frame_nr_for(ViewportId::ROOT)
}

/// [`frame_nr`] for passes. A frame can have several.
///
/// # Arguments
///
/// * `ctx` - the context, in the pass of any window.
///
/// # Returns
///
/// The count, which only grows.
pub(crate) fn pass_nr(ctx: &egui::Context) -> u64 {
    ctx.cumulative_pass_nr_for(ViewportId::ROOT)
}
