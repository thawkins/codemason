//! The dock kept in line with the App: which panes are shown and in front, and
//! the layout saved to its file.
//!
//! Dependencies: `egui`, `craft-ui` for the dock, `codemason-app-core` for the
//! App, [`crate::dock`] for the panes and their layout, and
//! [`crate::panel_windows`] for the panes that are in windows of their own.

use std::collections::BTreeSet;
use std::path::PathBuf;

use codemason_app_core::app::PanelsInWindows;
use codemason_app_core::sessions_sidebar_state;
use craft_ui::docking::{Layout, PanelState};

use super::Shell;
use super::dock_view::tab_click_keys;
use crate::dialogs;
use crate::dock::{self, PaneId};
use crate::panels::workflow_tab;

/// The layout as it goes to its file.
pub(super) struct SavedLayout {
    path: PathBuf,
    layout: Layout<PaneId>,
    hidden: dock::HiddenPanes,
}

impl SavedLayout {
    /// Write the file. A failure is only logged.
    pub(super) fn write(&self) {
        if let Err(err) = dock::save_dock(&self.path, &self.layout, &self.hidden) {
            tracing::warn!(path = %self.path.display(), %err, "cannot save GUI layout");
        }
    }
}

impl Shell {
    /// Hide or show the dock's panes to match the App's flags. A pane that has a
    /// window of its own is not in the dock.
    pub(super) fn sync_panes(&mut self, ctx: &egui::Context) {
        let (app, windows, came_back) = (&self.app, &self.windows, self.came_back);
        let sidebar_was_front = self.layout.panel_state(&PaneId::Sessions) == PanelState::Front;
        let shown_before: BTreeSet<PaneId> = PaneId::ALL
            .into_iter()
            .filter(|pane| self.layout.contains(pane))
            .collect();
        match dock::sync_visibility(&mut self.layout, &mut self.hidden, |pane| {
            !windows.has_pane(pane) && (dock::pane_wanted(app, pane) || came_back == Some(pane))
        }) {
            Ok(true) => {
                self.layout_dirty = true;
                ctx.request_repaint();
                // A pane that has just come back fades in.
                let now = ctx.input(|i| i.time);
                for pane in PaneId::ALL {
                    if self.layout.contains(&pane) && !shown_before.contains(&pane) {
                        self.opened.insert(pane, now);
                    }
                }
                if shown_before.contains(&PaneId::Sessions)
                    && self.windows.has_pane(PaneId::Sessions)
                {
                    // The tab beside it has come to the front, as after a click on it.
                    self.left_tab_keys
                        .push(tab_click_keys(&self.layout, &self.app));
                }
                // A pane toggled on in the focused sidebar's tab group (Alt+I,
                // Alt+M) is now in front of it. The TUI shows both side by
                // side; here the new pane stays in front and the sidebar gives
                // up the keyboard, as a press outside it does, so keys never
                // go to a covered pane.
                if self.app.sidebar.focused
                    && sidebar_was_front
                    && self.layout.panel_state(&PaneId::Sessions) == PanelState::Open
                {
                    sessions_sidebar_state::unfocus(&mut self.app);
                }
            }
            Ok(false) => {}
            Err(err) => tracing::warn!(%err, "dock visibility sync failed"),
        }
    }

    /// Bring the dock and the panel windows in line with the App: which panes
    /// are shown, which are in front, and what was asked for since the last frame.
    pub(super) fn sync_dock(&mut self, ctx: &egui::Context) {
        self.raise_wanted_panels(ctx);
        if !self.app.diff_pane.shown {
            self.windows.remove(&PaneId::Diff.into());
        }
        self.sync_panes(ctx);
        // Before the request for the workflow: a run that starts in a session
        // that has just been opened is shown.
        self.follow_transcript_request(ctx);
        self.follow_workflow_request(ctx);
        self.follow_workflow_window_requests(ctx);
        self.follow_permission(ctx);
        // Jump to the end, and the research chip.
        if crate::panels::messages::is_scroll_requested(ctx) {
            self.bring_to_front(ctx, PaneId::Messages);
        }
        let is_front = |pane| self.layout.panel_state(&pane) == PanelState::Front;
        if !is_front(PaneId::Messages) {
            dialogs::context_menu::clear_transcript_area(ctx);
        }
        let windows = &self.windows;
        self.app.note_workflow_tab_front(is_front(PaneId::Workflow));
        self.app.note_panels_in_windows(PanelsInWindows {
            context: windows.has_pane(PaneId::Context),
            autofix: windows.has_pane(PaneId::Autofix),
            log: windows.has_pane(PaneId::Log),
        });
        // A layout loaded with the sidebar hidden kept the fixed tabs where
        // they were; pin them as soon as the sidebar is back.
        let is_away = |pane| windows.has_pane(pane);
        match dock::pin_left_tabs_except(&mut self.layout, &mut self.hidden, is_away) {
            Ok(true) => {
                self.layout_dirty = true;
                ctx.request_repaint();
            }
            Ok(false) => {}
            Err(err) => tracing::debug!(%err, "fixed tabs not pinned"),
        }
        self.front_key_panes(ctx);
        self.sync_pinned_tabs(ctx);
    }

    /// Bring the transcript to the front when a permission is asked for: the prompt is
    /// locked until it is answered, so its card must be in sight. The Workflow tab
    /// draws the card itself and stays.
    fn follow_permission(&mut self, ctx: &egui::Context) {
        let front = self.app.session.permission_queue.front();
        let asked = front
            .filter(|_| dialogs::asks_permission(&self.app))
            .map(|request| request.id.clone());
        if asked == self.followed_permission {
            return;
        }
        self.followed_permission = asked;
        let is_workflow = self.layout.panel_state(&PaneId::Workflow) == PanelState::Front;
        if self.followed_permission.is_some() && !is_workflow {
            self.bring_to_front(ctx, PaneId::Messages);
        }
    }

    /// Bring the transcript to the front if a session was opened or selected.
    pub(super) fn follow_transcript_request(&mut self, ctx: &egui::Context) {
        let Some(request) = self.app.take_transcript_request() else {
            return;
        };
        self.bring_to_front(ctx, PaneId::Messages);
        // A person who goes through the sessions in the sidebar stays there.
        if self.app.sidebar.focused && self.app.sidebar.visible {
            return;
        }
        if request.gets_keyboard && !self.runs_queued {
            self.raise_main_from_window(ctx);
            self.in_main_window(ctx, workflow_tab::keyboard::give_up);
            return;
        }
        let workflow = self.layout.panel_state(&PaneId::Workflow);
        if workflow != PanelState::Front {
            self.in_main_window(ctx, |ctx, app| {
                workflow_tab::keyboard::give_up_unless_typing(ctx, app, true);
            });
        } else {
            self.in_main_window(ctx, |ctx, app| {
                workflow_tab::keyboard::give_up_unless_typing(ctx, app, false);
            });
        }
    }

    /// Bring the Workflow tab to the front if something has asked for what it shows.
    pub(super) fn follow_workflow_request(&mut self, ctx: &egui::Context) {
        if let Some(request) = self.app.take_workflow_tab_request() {
            self.bring_to_front(ctx, PaneId::Workflow);
            if request.gets_keyboard && !self.runs_queued {
                self.raise_main_from_window(ctx);
                self.in_main_window(ctx, workflow_tab::keyboard::request);
            }
        }
    }

    /// Bring `pane` to the front of its tab group, and its window, if it was
    /// moved to one, before the others.
    pub(super) fn bring_to_front(&mut self, ctx: &egui::Context, pane: PaneId) {
        self.raise_panel(ctx, pane);
        match dock::bring_to_front(&mut self.layout, pane) {
            Ok(true) => {
                self.layout_dirty = true;
                ctx.request_repaint();
            }
            Ok(false) => {}
            Err(err) => tracing::debug!(?pane, %err, "pane not brought to front"),
        }
        if self.layout.contains(&pane) {
            self.raised = Some(pane);
        }
    }

    /// Go to the transcript, the Workflow tab or the session map: it comes to the
    /// front, and what is typed goes to the workflow, or for the other two to the
    /// prompt. The first two are always in the main window. A map in a window of its own
    /// leaves the keyboard of the main window where it is.
    pub(super) fn go_to_tab(&mut self, ctx: &egui::Context, tab: PaneId) {
        self.bring_to_front(ctx, tab);
        if !self.windows.has_pane(tab) {
            self.raise_main_from_window(ctx);
        }
        if tab == PaneId::Workflow {
            self.in_main_window(ctx, workflow_tab::keyboard::take);
        } else if !self.windows.has_pane(tab) {
            self.in_main_window(ctx, workflow_tab::keyboard::give_up);
        }
        ctx.request_repaint();
    }

    /// Keep the left column's front tab in step with the App's panel flags.
    ///
    /// A flag app-core changed (`Alt+C`, `Alt+L`, `Alt+I`, `Alt+M`,
    /// `/log`, ...) brings its tab to the front, so the panel it
    /// turned on is the one the column shows; turning a panel off hands the
    /// front back to the sessions sidebar. The other direction - a tab the
    /// user picked - is handled where the click is applied
    /// (`show_dock`/`tab_click_keys`), so the panel a click turns on is the
    /// one seen in that same frame. app-core's hide side effects (dropping a
    /// pane's selection and context menu, the status line) run through
    /// `App::handle_key` with the panel's own toggle chord.
    fn sync_pinned_tabs(&mut self, ctx: &egui::Context) {
        let wanted = dock::shown_left_tab(&self.app);
        if wanted != self.left_tab_shown {
            if wanted.is_some() && self.app.sidebar.focused {
                // The sidebar would take the front back next frame
                // (`front_key_panes`); it gives up the keyboard as when
                // another pane covers it.
                sessions_sidebar_state::unfocus(&mut self.app);
            }
            let target = wanted.unwrap_or(PaneId::Sessions);
            if self.layout.contains(&target) {
                match dock::bring_to_front(&mut self.layout, target) {
                    Ok(true) => {
                        self.layout_dirty = true;
                        ctx.request_repaint();
                    }
                    Ok(false) => {}
                    Err(err) => tracing::debug!(?target, %err, "left tab not synced"),
                }
            }
        }
        self.left_tab_shown = dock::shown_left_tab(&self.app);
    }

    /// Bring a pane app-core has just started sending the keyboard to to
    /// the front of its tab group, and keep the sessions sidebar in front
    /// while it has the keyboard (it shares a group with Memory; the TUI
    /// never covers it).
    fn front_key_panes(&mut self, ctx: &egui::Context) {
        let takes: BTreeSet<PaneId> = PaneId::ALL
            .into_iter()
            .filter(|pane| dock::pane_takes_keys(&self.app, *pane))
            .collect();
        let mut front: Vec<PaneId> = takes
            .iter()
            .copied()
            .filter(|pane| !self.key_panes.contains(pane) && *pane != PaneId::Sessions)
            .collect();
        // The sidebar goes last, so it wins a group it shares.
        if takes.contains(&PaneId::Sessions) {
            front.push(PaneId::Sessions);
        }
        for pane in front {
            match dock::bring_to_front(&mut self.layout, pane) {
                Ok(true) => {
                    self.layout_dirty = true;
                    ctx.request_repaint();
                }
                Ok(false) => {}
                Err(err) => tracing::debug!(?pane, %err, "pane not brought to front"),
            }
        }
        self.key_panes = takes;
    }

    /// Save a changed layout to the layout file once no pointer button is
    /// held, or at once when the window is asked to close.
    pub(super) fn save_layout_when_due(&mut self, ctx: &egui::Context) {
        if !self.layout_dirty {
            return;
        }
        if self.layout_file.is_none() {
            return;
        }
        let closing = ctx.input(|i| i.viewport().close_requested()) || !self.app.is_running;
        if !closing && ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        self.save_layout();
    }

    /// Save the layout to the layout file, if there is one.
    pub(super) fn save_layout(&mut self) {
        if let Some(layout) = self.layout_to_save() {
            layout.write();
        }
    }

    /// The layout as it is saved, if there is a file for it. It counts as saved then.
    pub(super) fn layout_to_save(&mut self) -> Option<SavedLayout> {
        let path = self.layout_file.clone()?;
        // The windows are not opened again, so their tabs are saved as docked.
        let mut away = self.windows.panes();
        away.retain(|pane| dock::pane_wanted(&self.app, *pane));
        let (layout, hidden) = dock::with_panes_back(&self.layout, &self.hidden, &away);
        self.layout_dirty = false;
        Some(SavedLayout {
            path,
            layout,
            hidden,
        })
    }
}
