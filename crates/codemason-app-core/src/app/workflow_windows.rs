//! Workflows with a window of their own, and the one way to make another
//! workflow than that of the main tab the current one.
//!
//! The [`App`] has one current workflow: [`App::workflow_editor`],
//! [`App::workflow_pane`] and [`App::workflow_side`]. At rest that is the one of
//! the main tab. What acts for the workflow of a window enters it first and puts
//! the main tab's back afterwards ([`App::enter_workflow`],
//! [`App::exit_workflow`]). That is done for every frame, so it only moves values.
//!
//! The current session does not change with it. The workflow of the main tab
//! belongs to whatever session is current. One with a window keeps the session and
//! folder that it had when it got the window ([`Home`]): its files are found and
//! its runs work in that folder, and its runs ask in that session.
//!
//! Dependencies: [`SessionOrigin`], which finds the session of a window.

use std::path::PathBuf;

use super::session_origin::SessionOrigin;
use super::state::App;
use super::workflow_editor::WorkflowEditor;
use crate::workflow_pane::{WorkflowPane, WorkflowSide};

/// Why a run does not start once the session of its window is closed.
const SESSION_CLOSED: &str = "The session of this workflow is closed, so nothing was started.";

/// Why a run does not start when its session could not be stored.
const NO_SESSION: &str = "No session could be created to show the run in, so nothing was started.";

/// Which workflow: that of the main tab, or of a window. It moves with the workflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WorkflowId(u64);

/// Where the workflow of a window belongs, whatever session is selected.
#[derive(Debug)]
struct Home {
    session: SessionOrigin,
    folder: PathBuf,
}

/// A workflow that is not the current one.
#[derive(Debug)]
struct Parked {
    id: WorkflowId,
    /// `None` for the one of the main tab.
    home: Option<Home>,
    editor: Box<WorkflowEditor>,
    pane: Box<WorkflowPane>,
    side: WorkflowSide,
}

impl Parked {
    /// The empty workflow of a main tab.
    fn empty(id: WorkflowId) -> Self {
        Self {
            id,
            home: None,
            editor: Box::default(),
            pane: Box::default(),
            side: WorkflowSide::default(),
        }
    }
}

/// Which workflow is current, and all the others.
///
/// Exactly one workflow has no home: that of the main tab. The current one is in
/// the fields of the [`App`] and every other one in `parked`, so the two together
/// are all workflows, also while one is entered.
#[derive(Debug)]
pub(super) struct WorkflowWindows {
    /// The id of the current workflow.
    current: WorkflowId,
    /// The home of the current workflow: `Some` while that of a window is entered.
    home: Option<Home>,
    /// In the order in which they got their windows. While one is entered, the main
    /// tab's is in its place.
    parked: Vec<Parked>,
    /// The number of the next id. None is used again.
    next: u64,
}

impl Default for WorkflowWindows {
    /// Only the workflow of the main tab.
    fn default() -> Self {
        Self {
            current: WorkflowId(0),
            home: None,
            parked: Vec::new(),
            next: 1,
        }
    }
}

/// Proof that the workflow of a window is current. Give it back to
/// [`App::exit_workflow`].
#[must_use]
#[derive(Debug)]
pub struct EnteredWorkflow(());

impl App {
    /// The workflow that is current: that of the main tab, unless one is entered.
    #[must_use]
    pub const fn workflow_id(&self) -> WorkflowId {
        self.workflow_windows.current
    }

    /// The workflows that have a window.
    ///
    /// # Returns
    ///
    /// Their ids in the order in which they got it, also while one is entered.
    #[must_use]
    pub fn workflow_windows(&self) -> Vec<WorkflowId> {
        let windows = &self.workflow_windows;
        let parked = windows.parked.iter();
        parked
            // The main tab's is where the entered one was.
            .map(|it| it.home.as_ref().map_or(windows.current, |_| it.id))
            .collect()
    }

    /// Give the workflow of the main tab a window, and the main tab an empty one.
    ///
    /// The workflow keeps all that it has, also its questions and its work in the
    /// background. It belongs to the current session and that session's folder from
    /// now on, so call it when no session is entered: then that is the selected one.
    ///
    /// # Returns
    ///
    /// The id of the workflow, which it had in the main tab already.
    pub fn open_workflow_window(&mut self) -> WorkflowId {
        debug_assert!(!self.is_swapped_in(), "the home is the selected session");
        let home = Home {
            session: self.session_origin(),
            folder: self.branch_directory(),
        };
        let windows = &mut self.workflow_windows;
        let mut empty = Parked::empty(WorkflowId(windows.next));
        windows.next += 1;
        let mut torn_off = match windows.parked.iter_mut().find(|it| it.home.is_none()) {
            Some(main) => std::mem::replace(main, empty),
            None => {
                self.exchange_workflow(&mut empty);
                empty
            }
        };
        torn_off.home = Some(home);
        let id = torn_off.id;
        self.workflow_windows.parked.push(torn_off);
        id
    }

    /// Make the workflow of a window the current one, until [`Self::exit_workflow`].
    /// The current session stays. Cheap enough for every frame.
    ///
    /// # Arguments
    ///
    /// * `id` - the workflow.
    ///
    /// # Returns
    ///
    /// `None`, with nothing done, when it has no window, or another one is entered.
    pub fn enter_workflow(&mut self, id: WorkflowId) -> Option<EnteredWorkflow> {
        if self.workflow_windows.home.is_some()
            || !self.exchange_with_parked(|it| it.id == id && it.home.is_some())
        {
            return None;
        }
        self.note_home_session_ids();
        Some(EnteredWorkflow(()))
    }

    /// Put the main tab's workflow back after [`Self::enter_workflow`].
    ///
    /// # Arguments
    ///
    /// * `entered` - what [`Self::enter_workflow`] returned.
    pub fn exit_workflow(&mut self, entered: EnteredWorkflow) {
        let EnteredWorkflow(()) = entered;
        self.exchange_with_parked(|it| it.home.is_none());
    }

    /// Make the first parked workflow that `is_wanted` the current one, and park the
    /// current one in its place.
    ///
    /// # Returns
    ///
    /// Whether there is one.
    fn exchange_with_parked(&mut self, is_wanted: impl FnMut(&&mut Parked) -> bool) -> bool {
        // Out of the App meanwhile, whose fields are exchanged.
        let mut parked = std::mem::take(&mut self.workflow_windows.parked);
        let wanted = parked.iter_mut().find(is_wanted);
        let is_there = wanted.map(|it| self.exchange_workflow(it)).is_some();
        self.workflow_windows.parked = parked;
        is_there
    }

    /// Exchange `parked` with the current workflow.
    const fn exchange_workflow(&mut self, parked: &mut Parked) {
        use std::mem::swap;
        // Named one by one, so that a new field cannot be forgotten here.
        let Parked {
            id,
            home,
            editor,
            pane,
            side,
        } = parked;
        swap(&mut self.workflow_windows.current, id);
        swap(&mut self.workflow_windows.home, home);
        swap(&mut self.workflow_editor, editor);
        swap(&mut self.workflow_pane, pane);
        swap(&mut self.workflow_side, side);
    }

    /// Remember the id of each window's session that had none when the workflow was
    /// torn off, and was stored since. With it the session is found again after it
    /// was closed and opened again.
    pub(super) fn note_home_session_ids(&mut self) {
        // Out of the App meanwhile, whose sessions are searched.
        let mut windows = std::mem::take(&mut self.workflow_windows);
        let parked = windows.parked.iter_mut().filter_map(|it| it.home.as_mut());
        for home in windows.home.iter_mut().chain(parked) {
            if home.session.id().is_none()
                && let Some(renewed) = self.renewed_origin(&home.session)
            {
                home.session = renewed;
            }
        }
        self.workflow_windows = windows;
    }

    /// The folder of the current workflow: its window's, or that of the current
    /// session ([`Self::branch_directory`]) for the workflow of the main tab.
    pub(super) fn workflow_folder(&self) -> PathBuf {
        let home = self.workflow_windows.home.as_ref();
        home.map_or_else(|| self.branch_directory(), |home| home.folder.clone())
    }

    /// The session in which a run of the current workflow starts and asks: its
    /// window's, or the current one for the workflow of the main tab. It is stored
    /// first if it has no id. Which session is current does not change.
    ///
    /// # Errors
    ///
    /// Why there is none, for a person: the window's session is closed, or it could
    /// not be stored.
    pub(super) fn ensure_workflow_session(&mut self) -> Result<String, &'static str> {
        let stored = |app: &mut Self| {
            app.ensure_session();
            app.session.session_id.clone()
        };
        let home = self.workflow_windows.home.as_ref();
        let id = match home.map(|home| home.session.clone()) {
            Some(origin) => self.with_origin(&origin, stored).ok_or(SESSION_CLOSED)?,
            None => stored(self),
        };
        id.ok_or(NO_SESSION)
    }

    /// The session that answers for an action on a run of the current workflow. It
    /// is empty when there is none: the action goes on, and the run asks in the
    /// session that started it.
    pub(super) fn workflow_action_viewer(&mut self) -> String {
        if self.workflow_windows.home.is_some() {
            return self.ensure_workflow_session().unwrap_or_default();
        }
        self.session.session_id.clone().unwrap_or_default()
    }
}
