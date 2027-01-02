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
//! What happens in the background reaches every workflow: the housekeeping pass
//! adopts the results of each ([`App::poll_workflows`]), and an event about a run
//! is told to all of them.
//!
//! Dependencies: [`SessionOrigin`], which finds the session of a window.

use std::path::{Path, PathBuf};
use std::time::Instant;

use super::session_origin::SessionOrigin;
use super::state::App;
use super::workflow_editor::{Next, WorkflowEditor};
use super::workflow_tab::{WorkflowTabRequest, requested_side, shown_sides};
use crate::workflow_pane::{WorkflowPane, WorkflowSide};

/// Why a run does not start once the session of its window is closed.
const SESSION_CLOSED: &str = "The session of this workflow is closed, so nothing was started.";

/// Why a run does not start when its session could not be stored.
const NO_SESSION: &str = "No session could be created to show the run in, so nothing was started.";

/// Which workflow: that of the main tab, or of a window. It moves with the workflow.
///
/// The default is the one that the main tab has when the program starts.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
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

    /// Whether it has a save, a start or an action that must not be lost.
    fn has_work_to_adopt(&self) -> bool {
        self.editor.is_committed() || self.pane.action.is_some()
    }

    fn as_any(&self) -> AnyWorkflow<'_> {
        AnyWorkflow {
            id: self.id,
            home: self.home.as_ref(),
            editor: &self.editor,
            pane: &self.pane,
            side: self.side,
        }
    }
}

/// What became of a workflow whose window a person wants to close.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum WorkflowClosing {
    /// It is in the main tab now.
    BackInMain,
    /// It is closed.
    Closed,
    /// The window stays: something is asked in it, or is being saved.
    Asks,
}

/// A workflow to look at, whether it is the current one or not.
pub(super) struct AnyWorkflow<'a> {
    id: WorkflowId,
    /// `None` for the one of the main tab.
    home: Option<&'a Home>,
    pub(super) editor: &'a WorkflowEditor,
    pub(super) pane: &'a WorkflowPane,
    side: WorkflowSide,
}

impl AnyWorkflow<'_> {
    /// Whether it has a window, so that it is not the one of the main tab.
    pub(super) const fn has_window(&self) -> bool {
        self.home.is_some()
    }

    /// Whether nothing is open, asked or done in it, so that nothing is lost with it.
    fn is_empty(&self) -> bool {
        self.editor.is_empty()
            && self.pane.action.is_none()
            && self.pane.note.is_empty()
            && !self.pane.has_opened_run()
    }

    /// Whether the workflow of a window can take its place in the main tab.
    ///
    /// Unlike for [`Self::is_empty`], a run that a person has opened counts only while
    /// it is on the side that is shown: behind the other one they are done with it, and
    /// it can be opened again. A note that is being typed cannot.
    fn has_room(&self) -> bool {
        // What was just asked for is shown in the next frame of the main window.
        let side = requested_side(self.editor, self.pane).unwrap_or(self.side);
        self.editor.is_empty()
            && self.pane.action.is_none()
            && self.pane.note.is_empty()
            && !(side == WorkflowSide::Run && self.pane.has_opened_run())
    }

    /// The session of the run on the side that is shown, once that is read.
    fn shown_run_session(&self) -> Option<&str> {
        let view = self.pane.run.as_ref()?;
        (self.side == WorkflowSide::Run).then_some(view.report.run.run_session_id.as_str())
    }

    /// Whether it shows a run that waits for an approval.
    fn shows_waiting_run(&self) -> bool {
        self.shown_run_session().is_some() && self.pane.run_waits
    }

    /// Whether the housekeeping pass has something to do for it, in its `folder`.
    fn is_pending(&self, folder: &Path) -> bool {
        let has_new_side = (self.editor.shown, self.pane.shown) != shown_sides(self.side, true);
        // A run that an action continued is followed only once adopted.
        self.pane.action.is_some()
            || self.editor.is_pending(folder)
            // Nobody sees the read of a hidden workflow pane.
            || (self.pane.shown && self.pane.is_reading())
            // The pass notes which side a window shows.
            || (self.home.is_some() && has_new_side)
    }
}

/// Which workflow is current, and all the others.
///
/// Exactly one workflow has no home: that of the main tab. The current one is in
/// the fields of the [`App`] and every other one in `parked`, so the two together
/// are all workflows, also while one is entered. What is in `leaving` is none any
/// more: only its work is waited for.
#[derive(Debug)]
pub(super) struct WorkflowWindows {
    /// The id of the current workflow.
    current: WorkflowId,
    /// The home of the current workflow: `Some` while that of a window is entered.
    home: Option<Home>,
    /// In the order in which they got their windows. While one is entered, the main
    /// tab's is in its place.
    parked: Vec<Parked>,
    /// Those whose window was taken away while a save, a start or an action ran,
    /// until that is adopted. Nothing else is done for them.
    leaving: Vec<Parked>,
    /// The number of the next id. None is used again.
    next: u64,
}

impl Default for WorkflowWindows {
    /// Only the workflow of the main tab.
    fn default() -> Self {
        Self {
            current: WorkflowId::default(),
            home: None,
            parked: Vec::new(),
            leaving: Vec::new(),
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

    /// Make another workflow, with what `editor` has open, and give it a window. The
    /// main tab keeps its own.
    ///
    /// # Arguments
    ///
    /// * `session` - the session that it belongs to, whichever is selected.
    /// * `folder` - the folder of that session.
    /// * `editor` - what it shows.
    ///
    /// # Returns
    ///
    /// Its id.
    pub(super) fn add_workflow_window(
        &mut self,
        session: SessionOrigin,
        folder: PathBuf,
        editor: WorkflowEditor,
    ) -> WorkflowId {
        let windows = &mut self.workflow_windows;
        let id = WorkflowId(windows.next);
        windows.next += 1;
        windows.parked.push(Parked {
            home: Some(Home { session, folder }),
            editor: Box::new(editor),
            ..Parked::empty(id)
        });
        id
    }

    /// The open workflow that the card with this number is about.
    ///
    /// # Returns
    ///
    /// Its id, and whether it has a window.
    pub(super) fn workflow_of_card(&self, number: u64) -> Option<(WorkflowId, bool)> {
        let mut all = self.every_workflow();
        let found = all.find(|it| it.editor.is_of_card(number))?;
        Some((found.id, found.has_window()))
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

    /// Put the main tab's workflow back after [`Self::enter_workflow`]. If the window
    /// was closed meanwhile, by an answer or once a save was done, its workflow goes.
    ///
    /// # Arguments
    ///
    /// * `entered` - what [`Self::enter_workflow`] returned.
    pub fn exit_workflow(&mut self, entered: EnteredWorkflow) {
        let EnteredWorkflow(()) = entered;
        let id = self.workflow_windows.current;
        let is_closed = std::mem::take(&mut self.workflow_editor.window_is_closed);
        self.exchange_with_parked(|it| it.home.is_none());
        if is_closed {
            self.remove_workflow_window(id);
        }
    }

    /// Do `act` with the workflow of the main tab as the current one, also while that
    /// of a window is entered.
    pub(super) fn with_main_workflow(&mut self, act: impl FnOnce(&mut Self)) {
        let entered = self.workflow_windows.home.is_some();
        let entered = entered.then_some(self.workflow_windows.current);
        self.exchange_with_parked(|it| it.home.is_none());
        act(self);
        if let Some(id) = entered {
            self.exchange_with_parked(|it| it.id == id);
        }
    }

    /// Do `act` with each workflow as the current one: that of the main tab first, then
    /// those of the windows in their order. The current one is so again afterwards.
    pub(super) fn with_every_workflow(&mut self, mut act: impl FnMut(&mut Self)) {
        self.with_main_workflow(|app| {
            act(app);
            for id in app.workflow_windows() {
                if let Some(entered) = app.enter_workflow(id) {
                    act(app);
                    app.exit_workflow(entered);
                }
            }
        });
    }

    /// Close the window of a workflow, because a person wants that. Call it when no
    /// workflow is entered.
    ///
    /// The workflow goes back to the main tab, with all that it has and does, if
    /// nothing is open there. From then on it follows the selected session. Otherwise
    /// it is closed: at once, once a running save or start is done, or after asking
    /// about unsaved changes in its window. A failed save and `Cancel` keep the
    /// window. One that closes later is not in [`Self::workflow_windows`] any more.
    ///
    /// # Arguments
    ///
    /// * `id` - the workflow.
    ///
    /// # Returns
    ///
    /// What became of it; [`WorkflowClosing::Closed`] when it has no window.
    pub fn close_workflow_window(&mut self, id: WorkflowId) -> WorkflowClosing {
        let closing = self.close_window_of(id);
        if closing != WorkflowClosing::Asks && self.quit_workflows().is_some() {
            // It can be the main tab alone now that has something to ask about.
            self.ask_to_quit();
        }
        closing
    }

    fn close_window_of(&mut self, id: WorkflowId) -> WorkflowClosing {
        debug_assert!(
            self.workflow_windows.home.is_none(),
            "a workflow is entered"
        );
        let mut others = self.workflow_windows.parked.iter();
        let Some(closing) = others.find(|it| it.id == id && it.home.is_some()) else {
            return WorkflowClosing::Closed;
        };
        if closing.as_any().is_empty() {
            self.remove_workflow_window(id);
            return WorkflowClosing::Closed;
        }
        if self.main_workflow_is_empty() {
            self.move_workflow_to_main_tab(id);
            return WorkflowClosing::BackInMain;
        }
        if let Some(entered) = self.enter_workflow(id) {
            self.ask_to_leave_workflow(Next::CloseWindow);
            self.exit_workflow(entered);
        }
        if self.workflow_windows().contains(&id) {
            WorkflowClosing::Asks
        } else {
            WorkflowClosing::Closed
        }
    }

    /// Whether nothing is open, asked or done in the main tab, so that the workflow of
    /// a window comes back there when the window is closed. Also while one is entered.
    ///
    /// A run that a person has opened there counts only while the tab shows its `Run`
    /// side. A note that is typed for an approval and a form that is filled in always
    /// count.
    #[must_use]
    pub fn main_workflow_is_empty(&self) -> bool {
        self.every_workflow()
            .any(|it| it.home.is_none() && it.has_room() && !self.has_draft(it.pane))
    }

    /// Whether the run that `pane` shows has a form that is being filled in.
    fn has_draft(&self, pane: &WorkflowPane) -> bool {
        let mut drafts = self.workflow_forms.keys();
        let view = pane.run.as_ref();
        view.is_some_and(|view| drafts.any(|draft| view.still_asks(draft)))
    }

    /// Whether the workflow of the main tab asks something, also while that of a window
    /// is entered: its question stops every window, until its answer is carried out.
    #[must_use]
    pub fn main_workflow_asks(&self) -> bool {
        self.every_workflow()
            .any(|it| it.home.is_none() && it.editor.shows_question())
    }

    /// Put the workflow of a window in the place of that of the main tab, which is
    /// dropped. No workflow is entered.
    fn move_workflow_to_main_tab(&mut self, id: WorkflowId) {
        let parked = &mut self.workflow_windows.parked;
        let Some(at) = parked.iter().position(|it| it.id == id) else {
            return;
        };
        let mut moved = parked.remove(at);
        moved.home = None;
        moved.editor.move_to_main_tab();
        moved.pane.shown = false;
        self.exchange_workflow(&mut moved);
    }

    /// Whether there are other workflows than the current one.
    pub(super) const fn has_several_workflows(&self) -> bool {
        !self.workflow_windows.parked.is_empty()
    }

    /// Another workflow than the current one that has `file` open, which is spelled
    /// as in [`WorkflowEditor::has_open`].
    pub(super) fn other_workflow_with(&self, file: &Path) -> Option<WorkflowId> {
        let mut others = self.workflow_windows.parked.iter();
        others.find(|it| it.editor.has_open(file)).map(|it| it.id)
    }

    /// The window that shows the run with this id, if there is one.
    pub(super) fn workflow_window_with_run(&self, run: &str) -> Option<WorkflowId> {
        let shows = |it: &AnyWorkflow<'_>| {
            it.home.is_some()
                && it.side == WorkflowSide::Run
                && it.pane.selected_run.as_deref() == Some(run)
        };
        self.every_workflow().find(shows).map(|it| it.id)
    }

    /// Have the window that has the workflow run `run` open come to the front and show
    /// it, with the keyboard, because a person has asked for the run. A window that shows
    /// its other side is only taken when none shows the run already. Call it when no
    /// workflow is entered.
    ///
    /// # Arguments
    ///
    /// * `run` - the full id of the run.
    ///
    /// # Returns
    ///
    /// Whether there is such a window.
    pub fn call_window_with_run(&mut self, run: &str) -> bool {
        let has_run = |it: &AnyWorkflow<'_>| {
            it.home.is_some() && it.pane.selected_run.as_deref() == Some(run)
        };
        let behind = || self.every_workflow().find(has_run).map(|it| it.id);
        let Some(window) = self.workflow_window_with_run(run).or_else(behind) else {
            return false;
        };
        self.bring_workflow_to_front(window, WorkflowSide::Run);
        true
    }

    /// Have another workflow than the current one come to the front with this side,
    /// and with the keyboard, because a person has asked for what it has.
    pub(super) fn bring_workflow_to_front(&mut self, id: WorkflowId, side: WorkflowSide) {
        let mut others = self.workflow_windows.parked.iter_mut();
        let Some(Parked { editor, pane, .. }) = others.find(|it| it.id == id) else {
            return;
        };
        let is_edit = side == WorkflowSide::Edit;
        (editor.raise, editor.asked_for) = (is_edit, is_edit);
        (pane.raise, pane.asked_for) = (!is_edit, !is_edit);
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
        self.folder_of(self.workflow_windows.home.as_ref())
    }

    fn folder_of(&self, home: Option<&Home>) -> PathBuf {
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

    /// Take the request of a workflow with a window to come to the front, if there
    /// is one, and choose the side that it is about. Call it when none is entered.
    ///
    /// # Returns
    ///
    /// The workflow and its request, once. With several of them, one at a time.
    pub fn take_workflow_window_request(&mut self) -> Option<(WorkflowId, WorkflowTabRequest)> {
        self.workflow_windows().into_iter().find_map(|id| {
            let entered = self.enter_workflow(id)?;
            let request = self.take_workflow_tab_request();
            self.exit_workflow(entered);
            Some((id, request?))
        })
    }

    /// The title of the window of a workflow. Cheap enough for every frame.
    ///
    /// # Arguments
    ///
    /// * `id` - the workflow.
    ///
    /// # Returns
    ///
    /// `codemason - <workflow>`: the open file, with `*` for unsaved changes, or the
    /// workflow of the run, whichever side is shown, or `Workflow` when nothing is
    /// open. `(answer needed)` follows while the workflow asks something, or shows a run
    /// that waits for an approval, and else `(proposal waiting)` while an agent's
    /// changes to the open file wait for the person.
    ///
    /// A run that is not read yet has its name from the list of runs. One that is
    /// not listed either is `Workflow` until it is read.
    #[must_use]
    pub fn workflow_window_title(&self, id: WorkflowId) -> String {
        let mut title = "codemason - ".to_string();
        let Some(workflow) = self.every_workflow().find(|it| it.id == id) else {
            return title + "Workflow";
        };
        let (editor, pane) = (workflow.editor, workflow.pane);
        let name = match workflow.side {
            WorkflowSide::Edit => editor.document.as_ref().map(|it| &it.file().name),
            WorkflowSide::Run => pane.run.as_ref().map_or_else(
                || {
                    let id = pane.selected_run.as_ref()?;
                    let listed = pane.runs.iter().find(|run| run.id == *id);
                    listed.map(|run| &run.name)
                },
                |view| Some(&view.report.run.name),
            ),
        };
        title.push_str(name.map_or("Workflow", |name| name));
        if workflow.side == WorkflowSide::Edit && editor.has_unsaved_changes() {
            title.push('*');
        }
        if editor.question.is_some() || workflow.shows_waiting_run() {
            title.push_str(" (answer needed)");
        } else if editor.proposal_number().is_some() {
            title.push_str(" (proposal waiting)");
        }
        title
    }

    /// Whether the current workflow shows a run that waits for an approval. Its window
    /// can be covered or minimized all the same.
    #[must_use]
    pub fn shown_workflow_run_waits(&self) -> bool {
        let mut all = self.every_workflow();
        all.next().is_some_and(|it| it.shows_waiting_run())
    }

    /// Whether the app was told that the run in `run_session` waits for an approval.
    pub(super) fn workflow_run_waits(&self, run_session: &str) -> bool {
        let mut approvals = self.workflow_approvals.iter();
        approvals.any(|(run, _)| run == run_session)
    }

    /// Have every workflow with the run in `run_session` say whether that waits for an
    /// approval as soon as the app is told, and not only once it is read again.
    pub(super) fn note_whether_run_waits(&mut self, run_session: &str) {
        let waits = self.workflow_run_waits(run_session);
        self.workflow_pane
            .note_whether_run_waits(run_session, waits);
        for it in &mut self.workflow_windows.parked {
            it.pane.note_whether_run_waits(run_session, waits);
        }
    }

    /// Select `step` wherever the run `id` is the one to show.
    pub(super) fn select_step_of_run(&mut self, id: &str, step: &str) {
        let parked = self.workflow_windows.parked.iter_mut();
        let panes = parked.map(|it| &mut it.pane);
        for pane in panes.chain([&mut self.workflow_pane]) {
            if pane.selected_run.as_deref() == Some(id) {
                pane.select_step(Some(step.to_string()));
            }
        }
    }

    /// Have the windows that show the run in `run_session` call for a person, as it has
    /// just begun to wait for an approval. It takes no keyboard: nobody has asked for
    /// it. The title of the Workflow tab says it for the main one. Call it when no
    /// workflow is entered.
    pub(super) fn call_for_waiting_run(&mut self, run_session: &str) {
        for it in &mut self.workflow_windows.parked {
            if it.home.is_some() && it.as_any().shown_run_session() == Some(run_session) {
                it.pane.raise = true;
            }
        }
    }

    /// Take the window of the workflow `id` away. The workflow is gone with it, but
    /// for a save, a start or an action that runs: that ends, and is adopted.
    ///
    /// Nothing is asked, and what the workflow would ask or show later is lost.
    /// Does nothing while this workflow is entered.
    pub(super) fn remove_workflow_window(&mut self, id: WorkflowId) {
        let parked = &mut self.workflow_windows.parked;
        let is_it = |it: &Parked| it.id == id && it.home.is_some();
        let Some(at) = parked.iter().position(is_it) else {
            return;
        };
        let mut removed = parked.remove(at);
        removed.editor.end_with_committed_work();
        if removed.has_work_to_adopt() {
            self.workflow_windows.leaving.push(removed);
        }
    }

    /// The workflows of the main tab and of all windows, also while one is entered.
    pub(super) fn every_workflow(&self) -> impl Iterator<Item = AnyWorkflow<'_>> {
        let windows = &self.workflow_windows;
        let current = AnyWorkflow {
            id: windows.current,
            home: windows.home.as_ref(),
            editor: &self.workflow_editor,
            pane: &self.workflow_pane,
            side: self.workflow_side,
        };
        std::iter::once(current).chain(windows.parked.iter().map(Parked::as_any))
    }

    /// The editors of [`Self::every_workflow`], to change one of them.
    pub(super) fn every_workflow_editor_mut(
        &mut self,
    ) -> impl Iterator<Item = &mut WorkflowEditor> {
        let parked = self.workflow_windows.parked.iter_mut();
        std::iter::once(&mut *self.workflow_editor).chain(parked.map(|it| &mut *it.editor))
    }

    /// [`Self::every_workflow`], and those that only wait for their work.
    fn every_workflow_and_leaving(&self) -> impl Iterator<Item = AnyWorkflow<'_>> {
        let leaving = self.workflow_windows.leaving.iter();
        self.every_workflow().chain(leaving.map(Parked::as_any))
    }

    /// Whether a save or a start runs in any workflow, or is not adopted yet, also of
    /// one whose window is closed.
    pub(super) fn has_committed_workflow_work(&self) -> bool {
        self.every_workflow_and_leaving()
            .any(|it| it.editor.is_committed())
    }

    /// Adopt what every workflow did in the background, start the reads that are
    /// due, and go on with a quit that waited for them. Called from the housekeeping
    /// pass, when no workflow is entered.
    ///
    /// Each one is entered for it, so that its result finds the folder and session
    /// that it was made for. That also notes the id of a session that was stored
    /// since ([`Self::note_home_session_ids`]).
    ///
    /// It also reads the requests of the agents' tools, in case their event was lost.
    pub(super) async fn poll_workflows(&mut self) {
        self.answer_workflow_desk();
        self.poll_workflow_editor().await;
        self.poll_workflow_action().await;
        self.refresh_workflow_pane();
        for id in self.workflow_windows() {
            let Some(entered) = self.enter_workflow(id) else {
                continue;
            };
            self.poll_workflow_editor().await;
            self.poll_workflow_action().await;
            if self.workflow_editor.window_is_closed {
                self.exit_workflow(entered);
                continue;
            }
            // A window is always on screen, so nobody has to say so, and what was
            // asked for is shown there at once.
            if let Some(side) = self.requested_workflow_side() {
                self.workflow_side = side;
            }
            self.note_workflow_tab_front(true);
            self.refresh_workflow_pane();
            self.exit_workflow(entered);
        }
        for mut leaving in std::mem::take(&mut self.workflow_windows.leaving) {
            self.exchange_workflow(&mut leaving);
            // What it asks nobody sees, so it does not stop a quit either.
            self.adopt_ended_workflow_work().await;
            self.poll_workflow_action().await;
            self.exchange_workflow(&mut leaving);
            if leaving.has_work_to_adopt() {
                self.workflow_windows.leaving.push(leaving);
            } else {
                leaving.editor.log_unseen();
            }
        }
        self.end_left_workflow_proposals();
        self.go_on_with_quit();
    }

    /// Whether the housekeeping pass has something to do for a workflow.
    pub(super) fn workflows_pending(&self) -> bool {
        !self.workflow_windows.leaving.is_empty()
            || self.workflow_drafting_pending()
            || self
                .every_workflow()
                .any(|it| it.is_pending(&self.folder_of(it.home)))
    }

    /// When a run that is shown is read next.
    pub(super) fn next_workflow_read(&self) -> Option<Instant> {
        self.every_workflow()
            .filter_map(|it| it.pane.next_read(&self.folder_of(it.home)))
            .min()
    }

    /// Whether the task of a workflow editor has ended and waits to be adopted.
    pub(super) fn workflow_work_is_done(&self) -> bool {
        self.every_workflow_and_leaving()
            .any(|it| it.editor.work_is_done())
    }

    /// The session in which an action, of whichever workflow, continues the run in
    /// `run_session`. See [`WorkflowPane::continuing_viewer`].
    pub(super) fn continuing_viewer<'a>(&'a self, run_session: &str) -> Option<&'a str> {
        self.every_workflow_and_leaving()
            .find_map(|it| it.pane.continuing_viewer(run_session))
    }

    /// Have every shown run read again, because a run has changed.
    pub(super) fn read_workflow_runs_again(&mut self) {
        self.workflow_pane.read_again = true;
        for it in &mut self.workflow_windows.parked {
            it.pane.read_again = true;
        }
    }

    /// Tell every workflow that the run in `run_session` has ended, so that none
    /// follows it any more.
    pub(super) fn note_workflow_run_end(&mut self, run_session: &str) {
        self.workflow_pane.note_run_end(run_session);
        self.workflow_editor.note_run_end(run_session);
        let windows = &mut self.workflow_windows;
        for it in windows.parked.iter_mut().chain(&mut windows.leaving) {
            it.pane.note_run_end(run_session);
            it.editor.note_run_end(run_session);
        }
        self.workflow_forms
            .retain(|form, _| form.run != run_session);
    }
}
