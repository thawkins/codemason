//! Dockable pane layout for the GUI window.
//!
//! The window's panes ([`PaneId`]) are arranged by craft-ui's docking model,
//! [`craft_ui::docking::Layout`]. This module builds the default arrangement,
//! shows and hides a pane while remembering where it was, and persists the
//! layout, with where each hidden pane was, as JSON at
//! `<config_dir>/codemason/gui-layout.json` ([`save_dock`], [`load_dock`]).
//!
//! # Visibility
//!
//! The App's own panel flags (`sidebar.visible`, `show_log`, ...) are the
//! single source of truth for which panes are shown: [`pane_wanted`] reads
//! them, and [`sync_visibility`] hides or shows each pane through
//! [`toggle_pane`] until the layout matches, so a hidden pane comes back
//! where it was. The shell runs the sync every frame; when the user closes a
//! pane from the dock's own chrome, [`close_in_app`] hides it through
//! app-core's own action or toggle chord, and the next sync hides it.
//!
//! # Fixed tabs
//!
//! The Context, log, tasks, memory and Auto-fix panes are fixed tabs
//! beside the sessions sidebar ([`PaneId::LEFT_TABS`], pinned by
//! [`pin_left_tabs`]): the dock's chrome neither closes, moves nor floats
//! them, and [`pane_wanted`] keeps them present whenever the sidebar is.
//! The sidebar's own tab stays too: moving it would take the whole column along. A
//! column that an older version let float is docked again when the layout is loaded.
//! Their flags pick the group's front tab rather than its membership, so
//! `Alt+C`, `Alt+L`, `Alt+I`, `Alt+M` and `Alt+X` bring one to the
//! front instead of displacing the others, and the shell turns the panel they
//! cover off when the user picks another tab.
//!
//! # Windows of their own
//!
//! The panes of [`PaneId::can_tear_off`], the fixed tabs among them, can be shown
//! in a window of their own instead ([`crate::panel_windows`]). The fixed tabs have
//! a menu for it and can be dragged out ([`crate::dock_tabs`]). A pane with a window
//! is not in the layout; [`with_panes_back`] puts it there for the saved file. The tabs
//! of the transcript and the workflow stay in it: what they show gets the window.
//!
//! The shell renders the layout with craft-ui's `DockArea` and maps each
//! pane to its panel (`crate::panels`).
//!
//! A pane app-core starts sending the keyboard to ([`pane_takes_keys`], e.g.
//! the sessions sidebar after `Alt+S`) is brought to the front of its tab
//! group ([`bring_to_front`]), so keys never go to a covered pane.
//!
//! Dependencies: `craft-ui` (feature `serde`) for the layout model,
//! `serde`/`serde_json` for persistence, `codemason-config` for the config
//! directory, `codemason-app-core` for the App's panel flags, and `tracing`
//! for load warnings.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Context;
use codemason_app_core::app::App;
use codemason_app_core::input_event::KeyInput;
use craft_ui::docking::{
    Action, DockError, Layout, Location, Node, PanelState, Permissions, Placement, Target, Zone,
};
use craft_ui::layout::{SplitAxis, SplitSize};
use serde::{Deserialize, Serialize};

/// File name of the persisted layout inside the codemason config directory.
const LAYOUT_FILE: &str = "gui-layout.json";

/// Identity of one dockable pane in the GUI window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum PaneId {
    /// The conversation transcript.
    Messages,
    /// The prompt editor.
    Prompt,
    /// The session list.
    Sessions,
    /// The tracing log.
    Log,
    /// The task list.
    Tasks,
    /// The memory browser.
    Memory,
    /// The context-window breakdown: a pinned tab beside the sessions
    /// sidebar (`Alt+C` brings it to the front).
    Context,
    /// The pull/merge requests Auto-fix watches: a pinned tab beside the
    /// sessions sidebar (`Alt+X` brings it to the front).
    Autofix,
    /// The queued prompts.
    Queue,
    /// The diff of an edit, opened from the transcript.
    Diff,
    /// The workflow editor or a workflow run: a tab beside the transcript.
    Workflow,
    /// The map of all active sessions: a tab beside the workflow.
    SessionMap,
}

impl PaneId {
    /// Every pane, in declaration order.
    pub const ALL: [Self; 12] = [
        Self::Messages,
        Self::Prompt,
        Self::Sessions,
        Self::Log,
        Self::Tasks,
        Self::Memory,
        Self::Context,
        Self::Autofix,
        Self::Queue,
        Self::Diff,
        Self::Workflow,
        Self::SessionMap,
    ];

    /// The pane's name, and the accessible label of its panel.
    ///
    /// A pane whose dock tab carries a count draws a title built by its own
    /// module (`crate::panels::sessions::tab_title` and its siblings for
    /// Context, Auto-fix, Tasks and Memory); this is the bare name those
    /// titles are built from.
    ///
    /// # Returns
    ///
    /// A short title-case name, e.g. `"Sessions"`.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Messages => "Transcript",
            Self::Prompt => "Prompt",
            Self::Sessions => "Sessions",
            Self::Log => "Log",
            Self::Tasks => "Tasks",
            Self::Memory => "Memory",
            Self::Context => "Context",
            Self::Autofix => "Auto-fix",
            Self::Queue => "Queue",
            Self::Diff => "Diff",
            Self::Workflow => "Workflow",
            Self::SessionMap => "Session map",
        }
    }

    /// What the dock's chrome may do with the pane.
    ///
    /// The transcript and the prompt are the window's canvas: they can neither move nor
    /// close. The transcript takes tabs, of which the workflow and the session map are
    /// two; the prompt takes none, so craft-ui draws it without a tab strip. The two tabs
    /// cannot be closed either, but moved. The Context, log, tasks, memory and Auto-fix
    /// panes are fixed tabs beside the sessions sidebar ([`Self::LEFT_TABS`]): they
    /// stay in their group and cannot be closed, moved or floated, but they take tabs
    /// and splits. The sidebar cannot be moved or floated either, because those tabs
    /// would follow it. Every other pane takes craft-ui's defaults.
    ///
    /// # Returns
    ///
    /// The pane's docking permissions.
    #[must_use]
    pub fn permissions(self) -> Permissions {
        match self {
            Self::Messages => Permissions {
                accepts_tabs: true,
                accepts_splits: true,
                ..Permissions::PROTECTED
            },
            Self::Prompt => Permissions {
                accepts_splits: true,
                ..Permissions::PROTECTED
            },
            Self::Workflow | Self::SessionMap => Permissions {
                closable: false,
                ..Permissions::default()
            },
            Self::Context | Self::Autofix | Self::Log | Self::Tasks | Self::Memory => Permissions {
                movable: false,
                floatable: false,
                closable: false,
                accepts_tabs: true,
                accepts_splits: true,
            },
            Self::Sessions => Permissions {
                movable: false,
                floatable: false,
                ..Permissions::default()
            },
            Self::Queue | Self::Diff => Permissions::default(),
        }
    }

    /// Whether the pane is a fixed tab of the left column: it sits beside the
    /// sessions sidebar, in [`Self::LEFT_TABS`] order, and the dock's chrome
    /// neither closes, moves nor floats it ([`Self::permissions`]). Its panel
    /// is turned on and off by its toggle chord instead, which brings its tab
    /// to the front (`App::show_log` and its siblings).
    ///
    /// # Returns
    ///
    /// `true` for the panes pinned beside the sidebar.
    #[must_use]
    pub const fn is_left_tab(self) -> bool {
        matches!(
            self,
            Self::Context | Self::Autofix | Self::Log | Self::Tasks | Self::Memory
        )
    }

    /// Whether the pane can be shown in a window of its own
    /// ([`crate::panel_windows`]).
    ///
    /// # Returns
    ///
    /// `true` for the session map, the diff and the tabs of the left column.
    #[must_use]
    pub const fn can_tear_off(self) -> bool {
        match self {
            Self::Diff
            | Self::Sessions
            | Self::Context
            | Self::Autofix
            | Self::Log
            | Self::Tasks
            | Self::Memory
            | Self::SessionMap => true,
            Self::Messages | Self::Workflow | Self::Prompt | Self::Queue => false,
        }
    }

    /// Whether the pane's tab can ask for a window of its own: the panes that leave
    /// the dock ([`Self::can_tear_off`]), the transcript and the workflow. The tabs of
    /// these two stay: the selected session gets the window, or the workflow that the
    /// tab shows, which is empty then.
    ///
    /// # Returns
    ///
    /// `true` for a tab that can be let go outside the main window.
    #[must_use]
    pub const fn can_ask_for_window(self) -> bool {
        matches!(self, Self::Messages | Self::Workflow) || self.can_tear_off()
    }

    /// Whether the pane has a tab that cannot be moved in the main window: the
    /// transcript, the sessions sidebar and the fixed tabs beside it.
    ///
    /// # Returns
    ///
    /// `true` for a tab that can only be let go outside.
    #[must_use]
    pub const fn is_fixed_tab(self) -> bool {
        matches!(self, Self::Messages | Self::Sessions) || self.is_left_tab()
    }

    /// The fixed tabs of the left column, after the sessions sidebar, in tab
    /// order.
    pub const LEFT_TABS: [Self; 5] = [
        Self::Context,
        Self::Autofix,
        Self::Log,
        Self::Tasks,
        Self::Memory,
    ];
}

/// The permissions that the dock draws `pane` with: [`PaneId::permissions`],
/// but the fixed tabs ([`PaneId::is_fixed_tab`]) can be picked up, to be let go outside
/// the window ([`crate::dock_tabs`]). For the drawing only: what the dock then
/// asks for is checked against [`PaneId::permissions`].
///
/// # Arguments
///
/// * `pane` - the pane.
///
/// # Returns
///
/// The permissions to draw the pane's tab with.
#[must_use]
pub fn drawn_permissions(pane: PaneId) -> Permissions {
    let permissions = pane.permissions();
    Permissions {
        movable: permissions.movable || pane.is_fixed_tab(),
        ..permissions
    }
}

/// Whether the App wants `pane` shown, read from the App's own flags.
///
/// The transcript, the workflow, the session map and the prompt are always shown. The
/// fixed tabs beside the sessions sidebar ([`PaneId::LEFT_TABS`]) go with the sidebar,
/// so hiding the sidebar still collapses the left column: they are shown while
/// `App::sidebar.visible` is, and one of them is shown on its own while its flag says
/// it is in front (`Alt+C`, `Alt+L`, `Alt+I`, `Alt+M`, `Alt+X`), so a panel turned on
/// with the sidebar hidden still appears. Their flags pick the group's front tab rather
/// than its membership, so the six coexist as tabs instead of displacing each other.
/// The input queue is drawn above the prompt (as in the TUI), so its pane stays closed.
///
/// # Arguments
///
/// * `app` - the App whose panel flags are read.
/// * `pane` - the pane in question.
///
/// # Returns
///
/// `true` when the pane should be in the layout.
#[must_use]
pub fn pane_wanted(app: &App, pane: PaneId) -> bool {
    match pane {
        PaneId::Messages | PaneId::Workflow | PaneId::SessionMap | PaneId::Prompt => true,
        PaneId::Context => app.sidebar.visible || app.show_context_panel,
        PaneId::Autofix => app.sidebar.visible || app.show_autofix_panel,
        PaneId::Log => app.sidebar.visible || app.show_log,
        PaneId::Tasks => app.sidebar.visible || app.show_tasks_panel,
        PaneId::Memory => app.sidebar.visible || app.show_memory,
        PaneId::Sessions => app.sidebar.visible,
        PaneId::Queue => false,
        PaneId::Diff => app.diff_pane.shown,
    }
}

/// The panel a fixed tab of the left column shows, read from the App's flags:
/// the one whose `show_*` flag is set, or `None` when they are all off (the
/// sidebar is in front). app-core sets at most one of them at a time.
///
/// # Arguments
///
/// * `app` - the App whose panel flags are read.
///
/// # Returns
///
/// The flagged pane, in [`PaneId::LEFT_TABS`] order.
#[must_use]
pub fn shown_left_tab(app: &App) -> Option<PaneId> {
    PaneId::LEFT_TABS
        .into_iter()
        .find(|pane| pane_is_flag_set(app, *pane))
}

/// Whether `pane`'s `show_*` flag is set, i.e. app-core wants its panel
/// visible in the left column.
///
/// # Arguments
///
/// * `app` - the App whose panel flags are read.
/// * `pane` - the fixed tab in question.
///
/// # Returns
///
/// `false` for a pane that is not a fixed tab of the left column.
#[must_use]
pub fn pane_is_flag_set(app: &App, pane: PaneId) -> bool {
    match pane {
        PaneId::Context => app.show_context_panel,
        PaneId::Autofix => app.show_autofix_panel,
        PaneId::Log => app.show_log,
        PaneId::Tasks => app.show_tasks_panel,
        PaneId::Memory => app.show_memory,
        PaneId::Messages
        | PaneId::Prompt
        | PaneId::Sessions
        | PaneId::Queue
        | PaneId::Diff
        | PaneId::Workflow
        | PaneId::SessionMap => false,
    }
}

/// Set `pane`'s `show_*` flag, and nothing else: app-core's own toggles also
/// turn the other panels off and drop selections.
///
/// # Arguments
///
/// * `app` - the App whose panel flag is set.
/// * `pane` - the fixed tab in question; any other pane has no such flag, and
///   nothing happens.
/// * `shown` - the new value.
pub fn set_flag(app: &mut App, pane: PaneId, shown: bool) {
    let flag = match pane {
        PaneId::Context => &mut app.show_context_panel,
        PaneId::Autofix => &mut app.show_autofix_panel,
        PaneId::Log => &mut app.show_log,
        PaneId::Tasks => &mut app.show_tasks_panel,
        PaneId::Memory => &mut app.show_memory,
        PaneId::Messages
        | PaneId::Prompt
        | PaneId::Sessions
        | PaneId::Queue
        | PaneId::Diff
        | PaneId::Workflow
        | PaneId::SessionMap => return,
    };
    *flag = shown;
}

/// Hide `pane` through app-core, as when the user closes it from the
/// dock's chrome, so every side effect of app-core's own hide runs (the
/// pane's text selection and context menu are dropped, the status line
/// says so, the sidebar preference is saved). The next
/// [`sync_visibility`] then hides the pane, keeping its place.
///
/// The sessions sidebar is hidden by app-core's own action here
/// (`sessions_sidebar_state::hide`). The log, tasks and memory panels are hidden by
/// their toggle chord, which the caller sends through `App::handle_key` exactly as the
/// keyboard shortcut does: this function returns it. The Diff pane (whose own `Close
/// diff` button hides it as well) has no toggle chord, so its flag hides it here. The
/// Workflow and Session map tabs and the pinned Context tab cannot be closed, so they
/// are left alone.
///
/// # Arguments
///
/// * `app` - the App whose pane is closed.
/// * `pane` - the closed pane; an always-shown or already hidden pane is
///   left alone.
///
/// # Returns
///
/// The key press to send to `App::handle_key`, if the pane is hidden by
/// its toggle chord.
pub fn close_in_app(app: &mut App, pane: PaneId) -> Option<KeyInput> {
    if !pane_wanted(app, pane) {
        return None;
    }
    let command = match pane {
        PaneId::Messages
        | PaneId::Workflow
        | PaneId::SessionMap
        | PaneId::Prompt
        | PaneId::Queue
        | PaneId::Context => {
            return None;
        }
        PaneId::Sessions => {
            codemason_app_core::sessions_sidebar_state::hide(app);
            return None;
        }
        PaneId::Diff => {
            app.diff_pane.shown = false;
            return None;
        }
        PaneId::Log | PaneId::Tasks | PaneId::Memory | PaneId::Autofix => panel_command(pane)?,
    };
    crate::keys::command_key_input(&craft_keymap::CommandRef::new(command))
}

/// The keymap command that toggles `pane`, for the panels app-core shows and
/// hides by a chord: the log, tasks and memory panels.
///
/// # Arguments
///
/// * `pane` - the pane in question.
///
/// # Returns
///
/// The command id (e.g. `panel.log`), or `None` for a pane with no toggle
/// command.
#[must_use]
pub const fn panel_command(pane: PaneId) -> Option<&'static str> {
    match pane {
        PaneId::Context => Some("panel.context"),
        PaneId::Autofix => Some("panel.autofix"),
        PaneId::Log => Some("panel.log"),
        PaneId::Tasks => Some("panel.tasks"),
        PaneId::Memory => Some("panel.memory"),
        PaneId::Messages
        | PaneId::Prompt
        | PaneId::Sessions
        | PaneId::Queue
        | PaneId::Diff
        | PaneId::Workflow
        | PaneId::SessionMap => None,
    }
}

/// Whether app-core sends the keyboard to `pane` now: the focused sessions
/// sidebar and the shown Memory panel (Up/Down move its cursor).
///
/// # Arguments
///
/// * `app` - the App whose key routing is read.
/// * `pane` - the pane in question.
///
/// # Returns
///
/// `true` when app-core's key handler acts on the pane.
#[must_use]
pub fn pane_takes_keys(app: &App, pane: PaneId) -> bool {
    match pane {
        PaneId::Sessions => app.sidebar.focused && app.sidebar.visible,
        PaneId::Memory => app.show_memory,
        PaneId::Messages
        | PaneId::Prompt
        | PaneId::Log
        | PaneId::Tasks
        | PaneId::Context
        | PaneId::Autofix
        | PaneId::Queue
        | PaneId::Diff
        | PaneId::Workflow
        | PaneId::SessionMap => false,
    }
}

/// Bring `pane` to the front of its tab group when it is in `layout` and
/// not already there.
///
/// # Errors
///
/// Returns the [`DockError`] craft-ui reports for the activation.
pub fn bring_to_front(layout: &mut Layout<PaneId>, pane: PaneId) -> Result<bool, DockError> {
    if !layout.contains(&pane) || layout.panel_state(&pane) == PanelState::Front {
        return Ok(false);
    }
    layout.apply(Action::Activate { panel: pane })?;
    Ok(true)
}

/// Hide or show panes until `layout` holds exactly the panes `wanted`
/// accepts, through [`toggle_pane`] (so a pane shown again goes back where
/// it was hidden). A pane that is shown again becomes the active tab of its
/// group.
///
/// # Arguments
///
/// * `layout` - the layout to change.
/// * `hidden` - the remembered locations of hidden panes.
/// * `wanted` - whether each pane should be shown, e.g. [`pane_wanted`].
///
/// # Returns
///
/// Whether the layout changed.
///
/// # Errors
///
/// Returns the first [`DockError`] craft-ui reports; the panes before it
/// are already synced.
pub fn sync_visibility(
    layout: &mut Layout<PaneId>,
    hidden: &mut HiddenPanes,
    wanted: impl Fn(PaneId) -> bool,
) -> Result<bool, DockError> {
    let mut changed = false;
    let had_transcript = layout.contains(&PaneId::Messages);
    for pane in PaneId::ALL {
        let shown = layout.contains(&pane);
        if shown != wanted(pane) {
            toggle_pane(layout, hidden, pane)?;
            if !shown {
                // A pane that comes back is brought to the front of its tab
                // group, as the TUI shows the panel its key turned on.
                layout.apply(Action::Activate { panel: pane })?;
            }
            changed = true;
        }
    }
    // The other tabs beside it, which are added after it, would cover it.
    if !had_transcript && layout.contains(&PaneId::Messages) {
        layout.apply(Action::Activate {
            panel: PaneId::Messages,
        })?;
    }
    Ok(changed)
}

/// Where each hidden pane was docked, keyed by pane, so showing it again
/// puts it back in the same place.
pub type HiddenPanes = BTreeMap<PaneId, Location<PaneId>>;

/// One tab group holding `panels`, with the first one active.
fn tabs(panels: Vec<PaneId>) -> Node<PaneId> {
    Node::Tabs { panels, active: 0 }
}

/// A split of `first` and `second` along `axis`, sized by `size`.
fn split(
    axis: SplitAxis,
    size: SplitSize,
    first: Node<PaneId>,
    second: Node<PaneId>,
) -> Node<PaneId> {
    Node::Split {
        axis,
        size,
        first: Box::new(first),
        second: Box::new(second),
    }
}

/// The width of the left column in the default layout: a fifth of the window,
/// so the transcript and the tabs above it keep most of the width. The sessions
/// sidebar and its fixed tabs scroll within that.
const LEFT_COLUMN: SplitSize = SplitSize::Ratio(0.20);

/// Build the layout a first launch (or an unreadable layout file) uses.
///
/// The sessions sidebar and the six fixed tabs beside it ([`PaneId::LEFT_TABS`]) form
/// the left column, a fifth of the window ([`LEFT_COLUMN`]); the
/// transcript, the workflow and the session map are tabs above the prompt in the
/// centre, with the transcript in front; the queue and diff panes share the right
/// column. Every [`PaneId`] is placed; [`sync_visibility`] then hides the ones the App
/// does not want, keeping their place.
///
/// # Returns
///
/// A layout that passes [`Layout::validate`].
pub fn default_layout() -> Layout<PaneId> {
    let mut left_tabs = vec![PaneId::Sessions];
    left_tabs.extend(PaneId::LEFT_TABS);
    let left = tabs(left_tabs);
    let chat = tabs(vec![PaneId::Messages, PaneId::Workflow, PaneId::SessionMap]);
    let centre = split(
        SplitAxis::Vertical,
        SplitSize::FixedSecond(120.0),
        chat,
        tabs(vec![PaneId::Prompt]),
    );
    let right = tabs(vec![PaneId::Queue, PaneId::Diff]);
    let main = split(SplitAxis::Horizontal, SplitSize::Ratio(0.75), centre, right);
    Layout {
        root: Some(split(SplitAxis::Horizontal, LEFT_COLUMN, left, main)),
        floating: Vec::new(),
    }
}

/// Put a floating sessions sidebar back at the left edge, with the tabs beside it.
/// Older versions let it float, and nothing there could dock it again. A hidden pane
/// of the left column forgets a floating place.
///
/// # Arguments
///
/// * `layout` - the layout to change.
/// * `hidden` - the remembered locations of hidden panes.
///
/// # Errors
///
/// Returns the [`DockError`] craft-ui reports for the move.
fn dock_floating_sidebar(
    layout: &mut Layout<PaneId>,
    hidden: &mut HiddenPanes,
) -> Result<(), DockError> {
    const SIDEBAR: PaneId = PaneId::Sessions;
    hidden.retain(|pane, place| {
        !(*pane == SIDEBAR || pane.is_left_tab()) || place.floating.is_none()
    });
    let mut windows = layout.floating.iter();
    if !windows.any(|window| window.contains(&SIDEBAR)) {
        return Ok(());
    }
    layout.apply(Action::MoveGroup {
        panel: SIDEBAR,
        to: Target::At {
            anchor: PaneId::Messages,
            placement: Placement::Edge(Zone::Left),
        },
    })?;
    // The move has split the root, with the column first.
    if let Some(Node::Split { size, .. }) = &mut layout.root {
        *size = LEFT_COLUMN;
    }
    Ok(())
}

/// Pin the fixed tabs of the left column into the sessions sidebar's tab
/// group, in [`PaneId::LEFT_TABS`] order after the sidebar's tab.
///
/// A layout saved before these panes became fixed tabs may have them
/// elsewhere (the log and tasks panes were in the right column, the memory
/// pane after another pane) or hidden; this moves each into the
/// group that holds the sessions sidebar, in order, and forgets where it was
/// hidden. A layout without the sessions sidebar (hidden) is left alone, so
/// the panes keep their hidden places; the shell calls this again each frame,
/// so they are pinned as soon as the sidebar is shown.
///
/// # Arguments
///
/// * `layout` - the layout to change.
/// * `hidden` - the remembered locations of hidden panes.
///
/// # Returns
///
/// Whether the layout changed.
///
/// # Errors
///
/// Returns the [`DockError`] craft-ui reports for the first move.
pub fn pin_left_tabs(
    layout: &mut Layout<PaneId>,
    hidden: &mut HiddenPanes,
) -> Result<bool, DockError> {
    pin_left_tabs_except(layout, hidden, |_| false)
}

/// [`pin_left_tabs`] without the panes that have a window of their own: they
/// stay out of the layout, and their places are kept.
///
/// # Arguments
///
/// * `layout` - the layout to change.
/// * `hidden` - the remembered locations of hidden panes.
/// * `is_away` - whether a pane has a window of its own.
///
/// # Returns
///
/// Whether the layout changed.
///
/// # Errors
///
/// Returns the [`DockError`] craft-ui reports for the first move.
pub fn pin_left_tabs_except(
    layout: &mut Layout<PaneId>,
    hidden: &mut HiddenPanes,
    is_away: impl Fn(PaneId) -> bool,
) -> Result<bool, DockError> {
    if !layout.contains(&PaneId::Sessions) {
        return Ok(false);
    }
    // Moving or opening a pane makes it its group's active tab, so remember
    // which of the group's panes was showing and put it back afterwards: a
    // migration must not drop the user onto the pane that moved last.
    let front_before = std::iter::once(PaneId::Sessions)
        .chain(PaneId::LEFT_TABS)
        .find(|pane| layout.panel_state(pane) == PanelState::Front);
    let mut changed = false;
    // Each pane goes before the tab that follows its predecessor, so the
    // group ends up in `LEFT_TABS` order whatever order they arrive in.
    let mut after = PaneId::Sessions;
    for pane in PaneId::LEFT_TABS {
        if is_away(pane) {
            continue;
        }
        hidden.remove(&pane);
        let next = match layout.location(&after).map(|at| at.placement) {
            Ok(Placement::Tab { before }) => before,
            Ok(_) | Err(_) => break,
        };
        if layout.contains(&pane) && next == Some(pane) {
            after = pane;
            continue;
        }
        let action = if layout.contains(&pane) {
            Action::Move {
                panel: pane,
                anchor: after,
                placement: Placement::Tab { before: next },
            }
        } else {
            Action::OpenAt {
                panel: pane,
                anchor: after,
                placement: Placement::Tab { before: next },
            }
        };
        layout.apply(action)?;
        changed = true;
        after = pane;
    }
    // The pane that was showing keeps the front; joining the group must not
    // cover a pane the user was reading.
    if let Some(front) = front_before.filter(|pane| layout.contains(pane)) {
        layout.apply(Action::Activate { panel: front })?;
    }
    Ok(changed)
}

/// Put `pane` in the transcript's tab group, right after `after`, or after the
/// transcript when a person has moved `after` out of that group. What is in front of
/// each group stays there.
///
/// The place of a hidden pane that was described by the old one of `pane` is
/// forgotten, because it would now lead beside the transcript.
///
/// # Arguments
///
/// * `layout` - the layout to change.
/// * `hidden` - the remembered locations of hidden panes.
/// * `pane` - the pane to put there.
/// * `after` - the tab before it.
///
/// # Errors
///
/// Returns the [`DockError`] craft-ui reports for the move.
fn place_chat_tab(
    layout: &mut Layout<PaneId>,
    hidden: &mut HiddenPanes,
    pane: PaneId,
    after: PaneId,
) -> Result<(), DockError> {
    hidden.remove(&pane);
    hidden.retain(|_, place| {
        let before = Placement::Tab { before: Some(pane) };
        place.placement != before && place.anchor != Some(pane) && !place.sibling.contains(&pane)
    });
    if !layout.contains(&PaneId::Messages) {
        // They are shown where they belong with the first frame.
        return Ok(());
    }
    let next_tab = |tab| match layout.location(&tab).map(|at| at.placement) {
        Ok(Placement::Tab { before }) => before,
        Ok(_) | Err(_) => None,
    };
    let mut group = std::iter::successors(Some(PaneId::Messages), |tab| next_tab(*tab));
    let anchor = group.find(|tab| *tab == after);
    let anchor = anchor.unwrap_or(PaneId::Messages);
    let placement = Placement::Tab {
        before: next_tab(anchor).filter(|next| *next != pane),
    };
    let is_front = |it: &PaneId| *it != pane && layout.panel_state(it) == PanelState::Front;
    let front: Vec<PaneId> = PaneId::ALL.into_iter().filter(is_front).collect();
    layout.apply(if layout.contains(&pane) {
        Action::Move {
            panel: pane,
            anchor,
            placement,
        }
    } else {
        Action::OpenAt {
            panel: pane,
            anchor,
            placement,
        }
    })?;
    for tab in front {
        bring_to_front(layout, tab)?;
    }
    Ok(())
}

/// Give a layout that an older version has saved the tabs that this one has beside
/// the transcript. That version had the live view of a run in the right column, or
/// hidden, and no session map.
///
/// # Arguments
///
/// * `layout` - the layout to change.
/// * `hidden` - the remembered locations of hidden panes.
/// * `has_workflow` - whether the file says that the workflow is where a person
///   wants it ([`DockFile::workflow_tab`]).
/// * `has_map` - the same for the session map.
///
/// # Errors
///
/// Returns the [`DockError`] craft-ui reports for the move of the workflow. When the
/// map cannot be placed, the layout stays as it was before that.
fn place_new_chat_tabs(
    layout: &mut Layout<PaneId>,
    hidden: &mut HiddenPanes,
    has_workflow: bool,
    has_map: bool,
) -> Result<(), DockError> {
    let (transcript, workflow, map) = (PaneId::Messages, PaneId::Workflow, PaneId::SessionMap);
    if !(has_workflow && layout.contains(&workflow)) {
        place_chat_tab(layout, hidden, workflow, transcript)?;
        bring_to_front(layout, transcript)?;
    }
    if !(has_map && layout.contains(&map)) {
        let before = (layout.clone(), hidden.clone());
        if let Err(err) = place_chat_tab(layout, hidden, map, workflow) {
            // The rest is as the person wants it, and the map is shown where it can
            // be with the first frame.
            tracing::warn!(%err, "cannot place the session map beside the transcript");
            (*layout, *hidden) = before;
        }
    }
    Ok(())
}

/// Size the split holding the prompt pane so the pane is `height` points
/// tall, measured up from the split's bottom edge: the prompt grows and
/// shrinks at its top only.
///
/// # Arguments
///
/// * `layout` - the layout to change.
/// * `height` - the prompt pane's wanted height, in points.
///
/// # Returns
///
/// `true` when the split's size changed.
pub fn fit_prompt(layout: &mut Layout<PaneId>, height: f32) -> bool {
    fn fit(node: &mut Node<PaneId>, height: f32) -> bool {
        let Node::Split {
            axis,
            size,
            first,
            second,
        } = node
        else {
            return false;
        };
        let holds_prompt =
            matches!(&**second, Node::Tabs { panels, .. } if panels == &[PaneId::Prompt]);
        if *axis == SplitAxis::Vertical && holds_prompt {
            let fitted = SplitSize::FixedSecond(height);
            let same = matches!(size, SplitSize::FixedSecond(now) if (*now - height).abs() <= 0.5);
            if !same {
                *size = fitted;
            }
            return !same;
        }
        fit(first, height) || fit(second, height)
    }
    if !height.is_finite() || height <= 0.0 {
        return false;
    }
    layout.root.as_mut().is_some_and(|root| fit(root, height))
}

/// Hide `pane` if it is in `layout`, otherwise show it again.
///
/// Hiding records the pane's [`Location`] in `hidden` before closing it.
/// Showing restores it at that location while the panes it was next to are
/// still shown. Otherwise (nothing recorded, or its neighbours hidden too)
/// the pane goes where [`default_layout`] puts it among the panes shown
/// now, and only when that fails at craft-ui's default place.
///
/// # Arguments
///
/// * `layout` - the layout to change.
/// * `hidden` - the remembered locations of hidden panes.
/// * `pane` - the pane to toggle.
///
/// # Errors
///
/// Returns the [`DockError`] craft-ui reports when the layout is invalid or
/// the change is rejected; `layout` is then unchanged.
pub fn toggle_pane(
    layout: &mut Layout<PaneId>,
    hidden: &mut HiddenPanes,
    pane: PaneId,
) -> Result<(), DockError> {
    if layout.contains(&pane) {
        let location = layout.location(&pane)?;
        layout.apply(Action::Close { panel: pane })?;
        hidden.insert(pane, location);
        return Ok(());
    }
    let remembered = hidden
        .remove(&pane)
        .filter(|location| place_still_exists(layout, location));
    if let Some(location) = remembered {
        match layout.restore(pane, &location) {
            Ok(()) => return Ok(()),
            Err(err) => tracing::debug!(?pane, %err, "saved pane location unusable"),
        }
    }
    if let Some(location) = designed_location(layout, pane) {
        match layout.restore(pane, &location) {
            Ok(()) => return Ok(()),
            Err(err) => tracing::debug!(?pane, %err, "designed pane location unusable"),
        }
    }
    open_default(layout, pane)
}

/// Whether `pane` floats over the others in the main window.
///
/// # Arguments
///
/// * `layout` - the layout.
/// * `pane` - the pane.
#[must_use]
pub fn is_floating(layout: &Layout<PaneId>, pane: PaneId) -> bool {
    layout.floating.iter().any(|window| window.contains(&pane))
}

/// Dock a floating pane again, in front of its tab group. Nothing happens for one that
/// does not float.
///
/// # Arguments
///
/// * `layout` - the layout to change.
/// * `pane` - the pane.
/// * `place` - where it was docked before. Without it, or when what was beside it is
///   not docked any more, the pane goes where [`default_layout`] has it.
///
/// # Returns
///
/// Whether the layout changed.
///
/// # Errors
///
/// Returns the [`DockError`] craft-ui reports; `layout` is then unchanged.
pub fn dock_floating(
    layout: &mut Layout<PaneId>,
    pane: PaneId,
    place: Option<Location<PaneId>>,
) -> Result<bool, DockError> {
    if !is_floating(layout, pane) {
        return Ok(false);
    }
    let is_docked = |other: &PaneId| !is_floating(layout, *other);
    let place = place
        .filter(|it| it.floating.is_none() && it.anchor.iter().chain(&it.sibling).all(is_docked));
    let mut docked = layout.clone();
    docked.apply(Action::Close { panel: pane })?;
    let mut hidden: HiddenPanes = place.map(|it| (pane, it)).into_iter().collect();
    toggle_pane(&mut docked, &mut hidden, pane)?;
    docked.apply(Action::Activate { panel: pane })?;
    *layout = docked;
    Ok(true)
}

/// The layout and the hidden places as they are once `away`, panes in windows of
/// their own, are back. The windows are not opened again after a restart, so this
/// is what is saved. What is in front of a tab group stays there.
///
/// # Arguments
///
/// * `layout` - the layout without the panes.
/// * `hidden` - the remembered locations, also of those panes.
/// * `away` - the panes, in the order in which they left the layout.
///
/// # Returns
///
/// The layout and the hidden places with them. A pane that cannot be put back is
/// left out, and is shown at its default place later.
#[must_use]
pub fn with_panes_back(
    layout: &Layout<PaneId>,
    hidden: &HiddenPanes,
    away: &[PaneId],
) -> (Layout<PaneId>, HiddenPanes) {
    let (mut layout, mut hidden) = (layout.clone(), hidden.clone());
    let is_front = |pane: &PaneId| layout.panel_state(pane) == PanelState::Front;
    let front: Vec<PaneId> = PaneId::ALL.into_iter().filter(is_front).collect();
    // The last one first, as its place can be described by one that left before.
    for pane in away.iter().rev() {
        if !layout.contains(pane)
            && let Err(err) = toggle_pane(&mut layout, &mut hidden, *pane)
        {
            tracing::warn!(?pane, %err, "tab not put back");
        }
    }
    for pane in front {
        if let Err(err) = bring_to_front(&mut layout, pane) {
            tracing::warn!(?pane, %err, "tab not kept in front");
        }
    }
    (layout, hidden)
}

/// Whether the place `location` describes is still in `layout`: its
/// anchor and every pane of the sibling subtree it was split from are
/// shown. A place next to panes that have since been hidden would put the
/// pane beside only part of what it was next to.
fn place_still_exists(layout: &Layout<PaneId>, location: &Location<PaneId>) -> bool {
    location
        .anchor
        .as_ref()
        .is_none_or(|anchor| layout.contains(anchor))
        && location.sibling.iter().all(|pane| layout.contains(pane))
}

/// Where [`default_layout`] puts `pane` among the panes `layout` shows now:
/// the default layout with every other pane `layout` does not show closed,
/// then `pane`'s place in it.
fn designed_location(layout: &Layout<PaneId>, pane: PaneId) -> Option<Location<PaneId>> {
    let mut designed = default_layout();
    for other in PaneId::ALL {
        if other != pane && !layout.contains(&other) && designed.contains(&other) {
            designed.apply(Action::Close { panel: other }).ok()?;
        }
    }
    designed.location(&pane).ok()
}

/// Open `pane` at craft-ui's default place for a panel with no anchor.
fn open_default(layout: &mut Layout<PaneId>, pane: PaneId) -> Result<(), DockError> {
    layout
        .apply(Action::Open {
            panel: pane,
            anchor: None,
        })
        .map(|_closed| ())
}

/// Resolve where the layout is persisted:
/// `<config_dir>/codemason/gui-layout.json`.
///
/// # Returns
///
/// `None` when the platform config directory cannot be determined.
pub fn layout_path() -> Option<PathBuf> {
    codemason_config::config::Config::global_config_dir().map(|dir| dir.join(LAYOUT_FILE))
}

/// The layout file: the layout and where each hidden pane was.
#[derive(Serialize)]
struct DockFile<'a> {
    layout: &'a Layout<PaneId>,
    hidden: &'a HiddenPanes,
    /// Always set: the workflow is where a person wants it, and not where an
    /// older version had it. Such a version leaves this out when it writes the
    /// file again.
    workflow_tab: bool,
    /// The same for the session map, which older versions do not have.
    session_map_tab: bool,
}

/// A layout file as read: the current format, or the older one holding the
/// bare layout only (written before hidden panes were saved).
#[derive(Deserialize)]
#[serde(untagged)]
enum StoredDock {
    /// `{ "layout": ..., "hidden": ... }`.
    Full {
        layout: Layout<PaneId>,
        #[serde(default)]
        hidden: HiddenPanes,
        /// See [`DockFile::workflow_tab`].
        #[serde(default)]
        workflow_tab: bool,
        /// See [`DockFile::session_map_tab`].
        #[serde(default)]
        session_map_tab: bool,
    },
    /// The bare layout.
    Bare(Layout<PaneId>),
}

/// Panes earlier versions had and this one does not: the Active agents and
/// Teams panes, whose rows and actions moved into the Sessions pane, and the
/// Profile pane, removed with the agent-loop profiler.
const REMOVED_PANES: [&str; 3] = ["ActiveAgents", "Teams", "Profile"];

/// `node` without the tab groups that held only [`REMOVED_PANES`]; `None` when
/// nothing is left of it.
fn without_empty_groups(node: Node<PaneId>) -> Option<Node<PaneId>> {
    match node {
        Node::Tabs { ref panels, .. } if panels.is_empty() => None,
        Node::Split {
            axis,
            size,
            first,
            second,
        } => match (without_empty_groups(*first), without_empty_groups(*second)) {
            (Some(first), Some(second)) => Some(split(axis, size, first, second)),
            (first, second) => first.or(second),
        },
        other => Some(other),
    }
}

/// `value`, a stored layout file, without the `REMOVED_PANES`: they are
/// taken out of every tab group (its `active` index kept in range) and out
/// of the hidden places, and a hidden place's optional reference to one (its
/// `anchor`, or the `before` of a tab placement) becomes `null`, so a layout
/// saved before they were removed still loads instead of falling back to the
/// default.
///
/// # Arguments
///
/// * `value` - the parsed layout file.
///
/// # Returns
///
/// The file without the removed panes.
#[must_use]
pub fn drop_removed_panes(value: serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    let removed = |v: &Value| v.as_str().is_some_and(|name| REMOVED_PANES.contains(&name));
    match value {
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .filter(|item| !removed(item))
                .map(drop_removed_panes)
                .collect(),
        ),
        Value::Object(map) => {
            let mut map: serde_json::Map<String, Value> = map
                .into_iter()
                .filter(|(key, _)| !REMOVED_PANES.contains(&key.as_str()))
                .map(|(key, item)| {
                    // `anchor` and `Tab.before` are `Option<PaneId>`: a
                    // removed pane there would fail the whole decode.
                    let item = if matches!(key.as_str(), "anchor" | "before") && removed(&item) {
                        Value::Null
                    } else {
                        drop_removed_panes(item)
                    };
                    (key, item)
                })
                .collect();
            let len = map.get("panels").and_then(Value::as_array).map(Vec::len);
            if let (Some(len), Some(active)) = (len, map.get_mut("active"))
                && active.as_u64().is_some_and(|at| at as usize >= len)
            {
                *active = Value::from(len.saturating_sub(1));
            }
            Value::Object(map)
        }
        other => other,
    }
}

/// Read the layout and the hidden panes' places persisted at `path` (see
/// [`save_dock`]); a file holding only a layout (the older format, or
/// [`save_layout`]) loads with no hidden places.
///
/// # Arguments
///
/// * `path` - the JSON layout file.
///
/// # Returns
///
/// The stored layout and hidden places, or [`default_layout`] with none
/// when the file is missing, cannot be parsed, or its layout fails
/// [`Layout::validate`]. An unreadable or invalid file is reported with
/// `tracing::warn!`. A hidden place recorded for a pane the layout shows is
/// dropped.
pub fn load_dock(path: &Path) -> (Layout<PaneId>, HiddenPanes) {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return (default_layout(), HiddenPanes::new());
        }
        Err(err) => {
            tracing::warn!(path = %path.display(), %err, "cannot read GUI layout; using default");
            return (default_layout(), HiddenPanes::new());
        }
    };
    let parsed = serde_json::from_str::<serde_json::Value>(&text)
        .map(drop_removed_panes)
        .and_then(serde_json::from_value::<StoredDock>)
        .map_err(|err| err.to_string())
        .map(|stored| match stored {
            StoredDock::Full {
                layout,
                hidden,
                workflow_tab,
                session_map_tab,
            } => (layout, hidden, (workflow_tab, session_map_tab)),
            StoredDock::Bare(layout) => (layout, HiddenPanes::new(), (false, false)),
        })
        .and_then(|(mut layout, hidden, has_tabs)| {
            layout.root = layout.root.and_then(without_empty_groups);
            layout.floating = std::mem::take(&mut layout.floating)
                .into_iter()
                .filter_map(|mut window| {
                    window.root = without_empty_groups(window.root)?;
                    Some(window)
                })
                .collect();
            layout
                .validate()
                .map(|()| (layout, hidden, has_tabs))
                .map_err(|err| err.to_string())
        });
    match parsed {
        Ok((mut layout, mut hidden, (has_workflow, has_map))) => {
            hidden.retain(|pane, _| !layout.contains(pane));
            if let Err(err) = place_new_chat_tabs(&mut layout, &mut hidden, has_workflow, has_map) {
                tracing::warn!(%err, "cannot place the workflow tab; using default");
                return (default_layout(), HiddenPanes::new());
            }
            if let Err(err) = dock_floating_sidebar(&mut layout, &mut hidden) {
                tracing::warn!(%err, "cannot dock the floating sidebar; using default");
                return (default_layout(), HiddenPanes::new());
            }
            if let Err(err) = pin_left_tabs(&mut layout, &mut hidden) {
                tracing::warn!(%err, "cannot pin the left column's fixed tabs; using default");
                return (default_layout(), HiddenPanes::new());
            }
            (layout, hidden)
        }
        Err(err) => {
            tracing::warn!(path = %path.display(), %err, "invalid GUI layout; using default");
            (default_layout(), HiddenPanes::new())
        }
    }
}

/// Read the layout persisted at `path`, without the hidden panes' places
/// (see [`load_dock`]).
///
/// # Arguments
///
/// * `path` - the JSON layout file.
///
/// # Returns
///
/// The stored layout, or [`default_layout`] when the file is missing, cannot
/// be parsed, or fails [`Layout::validate`].
pub fn load_layout(path: &Path) -> Layout<PaneId> {
    load_dock(path).0
}

/// Write `layout` and the hidden panes' places to `path` as pretty-printed
/// JSON (`{ "layout": ..., "hidden": ... }`), creating the parent directory
/// if needed, so a pane hidden at exit reopens where it was.
///
/// # Arguments
///
/// * `path` - the JSON layout file to write.
/// * `layout` - the layout to persist.
/// * `hidden` - where each hidden pane was docked.
///
/// # Errors
///
/// Returns an error when the directory cannot be created, the state cannot
/// be serialized, or the file cannot be written.
pub fn save_dock(path: &Path, layout: &Layout<PaneId>, hidden: &HiddenPanes) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let json = serde_json::to_string_pretty(&DockFile {
        layout,
        hidden,
        workflow_tab: true,
        session_map_tab: true,
    })
    .context("serializing GUI layout")?;
    std::fs::write(path, json).with_context(|| format!("writing {}", path.display()))
}

/// Write `layout` alone to `path` as pretty-printed JSON (the older file
/// format, with no hidden places; [`save_dock`] writes both), creating the
/// parent directory if needed.
///
/// # Arguments
///
/// * `path` - the JSON layout file to write.
/// * `layout` - the layout to persist.
///
/// # Errors
///
/// Returns an error when the directory cannot be created, the layout cannot
/// be serialized, or the file cannot be written.
pub fn save_layout(path: &Path, layout: &Layout<PaneId>) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let json = serde_json::to_string_pretty(layout).context("serializing GUI layout")?;
    std::fs::write(path, json).with_context(|| format!("writing {}", path.display()))
}
