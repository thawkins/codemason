//! The panels, sessions and workflows that are shown in windows of their own.
//!
//! [`PanelWindows`] is the list of them, with what each needs to open: its id,
//! its size and the place where it opens. The shell draws them
//! (`crate::shell`), each in frames of its own. It keeps a pane out of the dock
//! meanwhile, and shows a note ([`OWN_WINDOW_NOTE`]) in the place of a session. In the
//! place of a workflow it shows an empty one.
//!
//! Dependencies: `egui` (viewports), `codemason-app-core` for the number of a
//! workflow, `craft-window` (who draws the frame), [`crate::dock`] for the panes and
//! [`crate::main_thread`] for the application id.

use std::time::Duration;

use codemason_app_core::app::WorkflowId;
use craft_window::policy::Frame;
use egui::{Id, Pos2, Vec2, ViewportBuilder, ViewportCommand, ViewportId};

use crate::dock::PaneId;
use crate::main_thread::window_viewport;

/// Said over a window while a dialog of the main one waits for an answer.
pub const WAITING: &str = "Waiting for an answer in the main window";

/// Said in the main window in the place of a session that has its own window.
pub const OWN_WINDOW_NOTE: &str = "This session is open in its own window";

/// The button beside [`OWN_WINDOW_NOTE`] that raises the window.
pub const SHOW_WINDOW: &str = "Show window";

/// The button beside [`OWN_WINDOW_NOTE`] that closes the window.
pub const BRING_BACK: &str = "Bring it back";

/// The first size of a window with a workflow, the session map or a diff, in points.
const LARGE: Vec2 = Vec2::new(900.0, 700.0);

/// The first size of the other windows, in points.
const SMALL: Vec2 = Vec2::new(480.0, 640.0);

/// The least size of the window of a pane, in points.
const LEAST: Vec2 = Vec2::new(320.0, 240.0);

/// The first size of the window of a session, in points.
const SESSION: Vec2 = Vec2::new(720.0, 800.0);

/// The least size of the window of a session, in points.
const LEAST_SESSION: Vec2 = Vec2::new(420.0, 320.0);

/// How long a window has to get the focus, in seconds, before it asks for
/// attention instead. Not every desktop lets a program give a window the focus.
const FOCUS_WAIT: f64 = 0.3;

/// How far a window opens from the corner of the main one, in points.
const BESIDE: Vec2 = Vec2::new(40.0, 40.0);

/// The request to show a pane in a window of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TearOff {
    /// The pane. The transcript stands for the selected session, and the workflow
    /// tab for what is open in it.
    pub pane: PaneId,
    /// Where the pointer let go of its tab, in the main window's points.
    pub pointer: Option<Pos2>,
}

/// What a window shows.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum WindowKey {
    /// A pane that has left the dock.
    Panel(PaneId),
    /// The session with this id, with its transcript and prompt.
    Session(String),
    /// This workflow, with its editor and its run.
    Workflow(WorkflowId),
}

impl From<PaneId> for WindowKey {
    fn from(pane: PaneId) -> Self {
        Self::Panel(pane)
    }
}

impl From<&Self> for WindowKey {
    fn from(key: &Self) -> Self {
        key.clone()
    }
}

/// One open window.
#[derive(Debug, Clone)]
struct PanelWindow {
    key: WindowKey,
    /// The title it has on the desktop; `None` until it is open.
    title: Option<String>,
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
    /// Whether it was asked to come to the front.
    comes_to_front: bool,
}

/// The open windows, in the order in which they were opened.
#[derive(Debug, Default)]
pub struct PanelWindows {
    windows: Vec<PanelWindow>,
    /// The windows that may still get the focus, the main one included.
    raised: Vec<Raised>,
}

impl PanelWindows {
    /// Whether `key` has a window.
    ///
    /// # Arguments
    ///
    /// * `key` - the pane or session in question.
    #[must_use]
    pub fn contains(&self, key: &WindowKey) -> bool {
        self.windows.iter().any(|window| window.key == *key)
    }

    /// [`Self::contains`] for a pane.
    ///
    /// # Arguments
    ///
    /// * `pane` - the pane in question.
    #[must_use]
    pub fn has_pane(&self, pane: PaneId) -> bool {
        self.contains(&pane.into())
    }

    /// Open a window, or raise it when it is open.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the context that all windows share.
    /// * `key` - what the window shows.
    /// * `pointer` - where the pointer let go of its tab, in the main window's
    ///   points, if it was dragged off.
    pub fn open(&mut self, ctx: &egui::Context, key: &WindowKey, pointer: Option<Pos2>) {
        if self.contains(key) {
            self.raise(ctx, key);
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
        self.windows.push(PanelWindow {
            key: key.clone(),
            title: None,
            position,
        });
    }

    /// Bring the window of `key` to the front, if it has one.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the context that all windows share.
    /// * `key` - what the window shows.
    pub fn raise(&mut self, ctx: &egui::Context, key: &WindowKey) {
        if self.is_open(key) {
            self.raise_window(ctx, viewport_id(key));
        }
    }

    /// Let the window of `key` ask for attention, unless it has the focus. It
    /// does not come to the front, and stays minimized: nobody has asked for it.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the context that all windows share.
    /// * `key` - what the window shows.
    pub fn call_for(&mut self, ctx: &egui::Context, key: &WindowKey) {
        if self.is_open(key) {
            self.call_for_window(ctx, viewport_id(key), 0.0);
        }
    }

    /// [`Self::call_for`] when a person has just worked in the window. They may have
    /// gone to another program since its last frame, which still had the focus. So one
    /// that has it gets the time to say that it has lost it.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the context that all windows share.
    /// * `key` - what the window shows.
    pub fn call_for_unless_it_stays_focused(&mut self, ctx: &egui::Context, key: &WindowKey) {
        if self.is_open(key) {
            let window = viewport_id(key);
            let wait = if is_focused(ctx, window) {
                FOCUS_WAIT
            } else {
                0.0
            };
            self.call_for_window(ctx, window, wait);
        }
    }

    /// [`Self::call_for`] for the main window.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the context that all windows share.
    pub fn call_for_main(&mut self, ctx: &egui::Context) {
        self.call_for_window(ctx, ViewportId::ROOT, 0.0);
    }

    /// Let `window` ask for attention, unless it has the focus in `wait` seconds.
    fn call_for_window(&mut self, ctx: &egui::Context, window: ViewportId, wait: f64) {
        // One that may still get the focus asks by itself.
        if self.raised.iter().any(|raised| raised.window == window) {
            return;
        }
        self.raised.push(Raised {
            window,
            check_at: self.now(ctx) + wait,
            comes_to_front: false,
        });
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

    /// Bring `window` to the front, and look later whether that has worked. Once
    /// in a frame: a question is found both as a request for the workflow and as a
    /// dialog.
    fn raise_window(&mut self, ctx: &egui::Context, window: ViewportId) {
        let check_at = self.now(ctx) + FOCUS_WAIT;
        let mut raised = self.raised.iter();
        if raised.any(|it| it.window == window && it.comes_to_front && it.check_at >= check_at) {
            return;
        }
        ctx.send_viewport_cmd_to(window, ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd_to(window, ViewportCommand::Focus);
        self.raised.retain(|raised| raised.window != window);
        self.raised.push(Raised {
            window,
            check_at,
            comes_to_front: true,
        });
        ctx.request_repaint_of(ViewportId::ROOT);
    }

    /// egui's time, which all windows share. Each has it from its last frame, so
    /// that of the main window stands still while it is not drawn.
    fn now(&self, ctx: &egui::Context) -> f64 {
        std::iter::once(ViewportId::ROOT)
            .chain(self.open_ids())
            .map(|window| ctx.input_for(window, |i| i.time))
            .fold(0.0, f64::max)
    }

    /// Bring the main window to the front instead of the panel windows that may
    /// still get the focus, because a dialog waits there. One that only calls for
    /// attention goes on with that: nobody has asked for it.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the context that all windows share.
    pub fn raise_main_instead(&mut self, ctx: &egui::Context) {
        let count = self.raised.len();
        self.raised
            .retain(|raised| raised.window == ViewportId::ROOT || !raised.comes_to_front);
        if self.raised.len() < count {
            self.raise_main(ctx);
        }
    }

    /// Let the raised windows that did not get the focus ask for attention, once
    /// each. Call it in every frame of every window.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the context, in the pass of the window.
    pub fn follow_raised(&mut self, ctx: &egui::Context) {
        let now = self.now(ctx);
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
        self.open_ids().any(|window| is_focused(ctx, window))
    }

    /// The session whose window a person is working in.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the context that all windows share.
    ///
    /// # Returns
    ///
    /// Its full id, or `None` when no window of a session has the focus.
    #[must_use]
    pub fn focused_session(&self, ctx: &egui::Context) -> Option<String> {
        let mut open = self.windows.iter().filter(|window| window.title.is_some());
        open.find_map(|window| match &window.key {
            WindowKey::Session(id) if is_focused(ctx, viewport_id(&window.key)) => Some(id.clone()),
            _ => None,
        })
    }

    /// Forget the window of `key`. It closes with the next frame of the main window.
    ///
    /// # Arguments
    ///
    /// * `key` - what the window shows.
    pub fn remove(&mut self, key: &WindowKey) {
        self.windows.retain(|window| window.key != *key);
        let id = viewport_id(key);
        self.raised.retain(|raised| raised.window != id);
    }

    /// Note that the main window's frame opens the window of `key`, or keeps it
    /// open, with this title.
    ///
    /// # Arguments
    ///
    /// * `key` - what the window shows.
    /// * `title` - the title of the window.
    pub fn note_open(&mut self, key: &WindowKey, title: &str) {
        if let Some(window) = self.windows.iter_mut().find(|window| window.key == *key) {
            window.title = Some(title.to_string());
        }
    }

    /// Change the title of an open window on the desktop. egui does it only when
    /// the title is not the one of the last frame of the main window, and between
    /// two of them it can change and change back.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the context that all windows share.
    /// * `key` - what the window shows.
    /// * `title` - the title of the window.
    pub fn retitle(&mut self, ctx: &egui::Context, key: &WindowKey, title: &str) {
        let mut windows = self.windows.iter_mut();
        if let Some(window) = windows.find(|window| window.key == *key)
            && window.title.as_deref().is_some_and(|last| last != title)
        {
            window.title = Some(title.to_string());
            let command = ViewportCommand::Title(title.to_string());
            ctx.send_viewport_cmd_to(viewport_id(key), command);
        }
    }

    /// Whether the window of `key` is open by now.
    fn is_open(&self, key: &WindowKey) -> bool {
        let id = viewport_id(key);
        self.open_ids().any(|open| open == id)
    }

    /// The ids of the windows that are open by now. egui knows nothing of the
    /// others, and would open one without a pane for an id that it is asked about.
    ///
    /// # Returns
    ///
    /// The ids, in the order in which their windows were opened.
    pub fn open_ids(&self) -> impl Iterator<Item = ViewportId> {
        let open = self.windows.iter().filter(|window| window.title.is_some());
        open.map(|window| viewport_id(&window.key))
    }

    /// Whether a window waits for the main one to open it.
    ///
    /// # Returns
    ///
    /// `true` until that is drawn.
    #[must_use]
    pub fn has_waiting(&self) -> bool {
        self.windows.iter().any(|window| window.title.is_none())
    }

    /// The panes that have a window.
    ///
    /// # Returns
    ///
    /// The panes, in the order in which their windows were opened.
    #[must_use]
    pub fn panes(&self) -> Vec<PaneId> {
        let panes = self.windows.iter().filter_map(|window| match window.key {
            WindowKey::Panel(pane) => Some(pane),
            WindowKey::Session(_) | WindowKey::Workflow(_) => None,
        });
        panes.collect()
    }

    /// What the windows show.
    ///
    /// # Returns
    ///
    /// The keys, in the order in which the windows were opened.
    #[must_use]
    pub fn keys(&self) -> Vec<WindowKey> {
        self.windows
            .iter()
            .map(|window| window.key.clone())
            .collect()
    }

    /// What the window of `key` is opened with. It must be the same in every
    /// frame, apart from the title: egui carries out what changes.
    ///
    /// # Arguments
    ///
    /// * `key` - what the window shows.
    /// * `title` - the title of the window.
    /// * `frame` - who draws the window's frame, as for the main window.
    ///
    /// # Returns
    ///
    /// The builder, or `None` when there is no such window.
    #[must_use]
    pub fn builder(&self, key: &WindowKey, title: &str, frame: &Frame) -> Option<ViewportBuilder> {
        let window = self.windows.iter().find(|window| window.key == *key)?;
        let (size, least) = match key {
            WindowKey::Panel(PaneId::SessionMap | PaneId::Diff) | WindowKey::Workflow(_) => {
                (LARGE, LEAST)
            }
            WindowKey::Panel(_) => (SMALL, LEAST),
            WindowKey::Session(_) => (SESSION, LEAST_SESSION),
        };
        let mut builder = window_viewport()
            .with_title(title)
            .with_inner_size(size)
            .with_min_inner_size(least);
        if let Some(position) = window.position {
            builder = builder.with_position(position);
        }
        Some(craft_window::policy::apply(builder, frame))
    }
}

/// The id of the window of `key`.
///
/// # Arguments
///
/// * `key` - what the window shows: a [`WindowKey`] or a pane.
///
/// # Returns
///
/// The same id every time the pane or session gets a window.
#[must_use]
pub fn viewport_id(key: impl Into<WindowKey>) -> ViewportId {
    ViewportId::from_hash_of(("codemason_panel_window", key.into()))
}

/// Whether `window` had the focus of the desktop when it was drawn last.
fn is_focused(ctx: &egui::Context, window: ViewportId) -> bool {
    ctx.input_for(window, |i| i.viewport().focused == Some(true))
}

/// What the counts of a panel window start from. egui counts the frames of a window
/// from 0 again when it is closed and opened, and what was recorded in the old one
/// would then look new.
#[derive(Debug, Clone, Copy, Default)]
struct Counts {
    /// Added to egui's count of the frames, and of the passes.
    base: (u64, u64),
    /// The sums in the last frame.
    last: (u64, u64),
}

impl Counts {
    /// The egui memory slot of the counts of `window`.
    fn slot(window: ViewportId) -> Id {
        Id::unique(("codemason_panel_window_counts", window))
    }

    /// The counts of the window being drawn. The main window never starts again.
    fn of(ctx: &egui::Context) -> Self {
        let slot = Self::slot(ctx.viewport_id());
        ctx.data(|d| d.get_temp(slot)).unwrap_or_default()
    }
}

/// Forget what a closed window of the same key has left, if the window being drawn
/// has just opened: its keyboard focus, which egui would give to this one, and its
/// records ([`frame_nr`]). Call it in every pass before anything reads them.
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
    let mut counts = Counts::of(ctx);
    if is_new {
        // A record of the frame before is still good, so leave one out.
        counts.base = (counts.last.0 + 2, counts.last.1 + 2);
    }
    counts.last = (
        counts.base.0 + ctx.cumulative_frame_nr(),
        counts.base.1 + ctx.cumulative_pass_nr(),
    );
    let slot = Counts::slot(ctx.viewport_id());
    ctx.data_mut(|d| d.insert_temp(slot, counts));
}

/// Forget the counts of `window`, which never opens again.
///
/// # Arguments
///
/// * `ctx` - the context that all windows share.
/// * `window` - the id of the closed window.
pub(crate) fn forget_window(ctx: &egui::Context, window: ViewportId) {
    ctx.data_mut(|d| d.remove::<Counts>(Counts::slot(window)));
}

/// The number of the frame of the window being drawn, for a record that is only good
/// for a few frames of that window.
///
/// # Arguments
///
/// * `ctx` - the context, in the pass of any window.
///
/// # Returns
///
/// The count, which only grows, also when the window is closed and opened.
#[doc(hidden)]
#[must_use]
pub fn frame_nr(ctx: &egui::Context) -> u64 {
    Counts::of(ctx).base.0 + ctx.cumulative_frame_nr()
}

/// [`frame_nr`] for passes. A frame can have several.
///
/// # Arguments
///
/// * `ctx` - the context, in the pass of any window.
///
/// # Returns
///
/// The count, which only grows, also when the window is closed and opened.
pub(crate) fn pass_nr(ctx: &egui::Context) -> u64 {
    Counts::of(ctx).base.1 + ctx.cumulative_pass_nr()
}
