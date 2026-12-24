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

use craft_window::policy::Frame;
use egui::{Pos2, Vec2, ViewportBuilder, ViewportCommand, ViewportId};

use crate::dock::PaneId;
use crate::main_thread::window_viewport;

/// The first size of a window with a workflow or a diff, in points.
const LARGE: Vec2 = Vec2::new(900.0, 700.0);

/// The first size of the other windows, in points.
const SMALL: Vec2 = Vec2::new(480.0, 640.0);

/// The least size of a window, in points.
const LEAST: Vec2 = Vec2::new(320.0, 240.0);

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

/// The open windows, in the order in which they were opened.
#[derive(Debug, Default)]
pub struct PanelWindows {
    windows: Vec<PanelWindow>,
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
            let id = viewport_id(pane);
            ctx.send_viewport_cmd_to(id, ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd_to(id, ViewportCommand::Focus);
        }
    }

    /// Forget the window of `pane`. It closes when it is not drawn any more.
    ///
    /// # Arguments
    ///
    /// * `pane` - the pane.
    pub fn remove(&mut self, pane: PaneId) {
        self.windows.retain(|window| window.pane != pane);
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
