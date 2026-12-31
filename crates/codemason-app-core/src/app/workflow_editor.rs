//! The workflow editor: opening, saving and running the open document, and the
//! questions these ask.
//!
//! Files are read and written by a task on the tokio runtime, never on the
//! calling thread. There is one task at a time. The housekeeping pass adopts its
//! result. A task that reads is dropped when something else starts, so its
//! result cannot reach another document. A save, and the start of a run, are
//! never dropped: whatever would leave the document waits for them.
//!
//! Only a person opens, changes, saves or starts anything here: the methods are
//! for a press in a frontend or a typed `/workflow` command. No tool, event,
//! timer or scheduled job may call them.
//!
//! Dependencies: [`crate::workflow_editor`] (the document),
//! `codemason_agent::workflow` (files and runs), [`crate::diff_view`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use codemason_agent::workflow::{
    Expected, LoadedWorkflow, PromptMode, Saved, Scope, WorkflowError, WorkflowFile, WorkflowInfo,
    WorkflowService, read_file, save_file,
};
use codemason_workflow::{EditError, Workflow, resolve_inputs};
use tokio::task::JoinHandle;

use super::App;
use super::command_place::MainOutcome;
use super::workflow_pane::{blocking, continued};
use crate::app::state::LogLevel;
use crate::diff_view::{FileDiff, file_diff};
use crate::workflow_dry_run::DryRunView;
use crate::workflow_editor::{Contents, Document};
use crate::workflow_pane::{ActionResult, WorkflowSide};

/// Why Run is refused while the document is saved.
const SAVING: &str = "The workflow is being saved";

/// Why Run is refused while a run is started.
const STARTING: &str = "A run is being started";

/// Why Run is refused while another file is opened, which would be forgotten.
const OPENING: &str = "Another workflow is being opened";

/// Why no dry run starts while the workflow is loaded for a run: the question about
/// that would come up over it.
const PREPARING: &str = "A run is being prepared";

/// Why a run does not start after the focus went to another folder.
const OTHER_FOLDER: &str = "Another folder has the focus now, so nothing was started.";

/// Why a run does not start after the text was changed.
const EDITED: &str = "The workflow has changed, so nothing was started.";

/// What to do about these two.
const RUN_AGAIN: &str = "Press Run again.";

/// The same while the question about the run is open.
const CANCEL_AND_RUN_AGAIN: &str = "Press Cancel, and then Run again.";

/// What a save says when it takes the place of preparing a run.
const STOPPED_BY_SAVE: &str = "Saving stopped the start of the run. Press Run again.";

/// What is said when quitting stops a workflow from being opened or run.
const STOPPED_BY_QUIT: &str = "Asking to quit stopped this. Open or run the workflow again.";

/// The state of the workflow editor.
#[derive(Debug, Default)]
pub struct WorkflowEditor {
    /// Whether the editor is on screen: the Workflow tab is in front and shows
    /// it. A hidden editor looks nothing up by itself.
    pub(super) shown: bool,
    /// Set to bring the editor to the front. Taken with
    /// [`App::take_workflow_tab_request`].
    pub raise: bool,
    /// Set as well when a person has just asked for what the editor shows, so
    /// that it gets the keyboard. It is not set for what comes up later, when
    /// they can be busy elsewhere.
    pub asked_for: bool,
    /// The open workflow. Without one the editor is a start screen.
    pub document: Option<Document>,
    /// The workflows that the start screen offers.
    pub found: Vec<WorkflowInfo>,
    /// Whether [`Self::found`] was read before, so that it can be used while it
    /// is read again.
    is_listed: bool,
    /// One line for each file that the start screen cannot offer.
    pub unreadable: Vec<String>,
    /// What the person is asked. Answer it with
    /// [`App::answer_workflow_question`].
    pub question: Option<Question>,
    /// The question that was answered, while the answer is carried out. It is
    /// asked again when that fails.
    answering: Option<Question>,
    /// How many times something was asked. See [`Asked::number`].
    asked: u64,
    /// How many documents were opened. See [`WorkflowEditor::document_number`].
    opened: u64,
    /// Why the last request failed, for a person. It belongs to the question if
    /// there is one.
    pub error: Option<String>,
    /// Why the last change of the document was refused, for a person.
    pub refused: Option<String>,
    /// Why the last dry run was refused, as [`Self::error`] says it. One that starts
    /// removes only that from there.
    dry_run_refused: Option<String>,
    /// The task that runs, or whose result is not adopted yet.
    work: Option<Work>,
    /// What to do once the document is saved.
    next: Option<Next>,
    /// Save once the task is done, because that was asked meanwhile.
    save_again: bool,
    /// The file is not known to hold what was last saved or opened: it was found
    /// different, or a save failed. The document can be the only copy.
    maybe_only_copy: bool,
    /// What the person agreed to lose by quitting, or by opening another file.
    discarded: Option<Contents>,
    /// The file of the document, spelled as [`one_spelling`] does, so that it is
    /// found to be open whatever name or path leads to it.
    file: Option<PathBuf>,
    /// The number of the card in a transcript that is about the document, which an
    /// agent drafted.
    card: Option<u64>,
    /// That draft came while the editor was not on screen, and still was not.
    pub(super) has_unseen_draft: bool,
    /// The person has left the document by closing its window, which goes once this
    /// workflow is not the current one any more.
    pub(super) window_is_closed: bool,
    /// Which file a run would use, as last looked up.
    lookup: Option<Lookup>,
    /// Look that up again. The last answer counts until then.
    lookup_again: bool,
    /// The question that one about quitting took the place of. It comes back when the
    /// app goes on, unless something else was asked. With it is what was to follow,
    /// which must not be done without the question.
    set_aside: Option<(Question, Option<Next>)>,
    /// A save that was asked for did not happen since a quit began to wait. One that
    /// succeeds makes up for it.
    save_has_failed: bool,
    /// The same for a run or anything else, which no save makes up for: the person has
    /// to see that it did not happen.
    other_has_failed: bool,
    /// The folder that [`Question::Start`] was asked for.
    start_folder: PathBuf,
    /// The sessions of runs that ended while a run was being started.
    ended_runs: Vec<String>,
}

/// What the workflow editor asks. No other request is done meanwhile, except
/// one that leaves the document: it replaces the question.
#[derive(Debug)]
pub enum Question {
    /// There are unsaved changes: `Save`, `Discard` or `Cancel`.
    Unsaved(Next),
    /// The file is not the one that was opened or saved last: `Overwrite`,
    /// `LoadFromDisk` or `Cancel`.
    Changed {
        /// What the file holds, or `None` when it was deleted. There is nothing
        /// to load then, so do not offer `LoadFromDisk`.
        on_disk: Option<String>,
        /// From what the file holds to the text in the editor.
        diff: FileDiff,
    },
    /// Whether to start a run: `Start` or `Cancel`.
    Start {
        /// What would run.
        loaded: LoadedWorkflow,
        /// The value of each input, for the person to change. An input without
        /// a default has none at first.
        inputs: BTreeMap<String, String>,
        /// With a cost limit, the models that it does not cover because they have
        /// no known price.
        unpriced: Vec<String>,
    },
}

impl Question {
    /// Whether it holds only for the window in which it is asked. See
    /// [`WorkflowEditor::move_to_main_tab`].
    const fn is_for_window(&self) -> bool {
        match self {
            Self::Unsaved(next) => next.is_for_window(),
            Self::Start { .. } => true,
            Self::Changed { .. } => false,
        }
    }
}

/// The question that is on screen.
#[derive(Debug, Clone, Copy)]
pub struct Asked<'a> {
    /// What is asked.
    pub question: &'a Question,
    /// Whether it was answered, and that is being carried out. It takes no other
    /// answer meanwhile.
    pub is_busy: bool,
    /// Differs each time that something is asked, also when it is the same again.
    pub number: u64,
}

/// What leaves the open document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    /// Close the open file.
    Close,
    /// Open the workflow of this name.
    Open(String),
    /// Make a workflow of this name.
    New(String),
    /// Close the window of the workflow, and the open file with it.
    CloseWindow,
    /// Quit the app.
    Quit,
}

impl Next {
    /// Whether it means the window in which it was asked for, or its folder.
    const fn is_for_window(&self) -> bool {
        match self {
            Self::Open(_) | Self::New(_) | Self::CloseWindow => true,
            Self::Close | Self::Quit => false,
        }
    }
}

/// An answer to a [`Question`], which says what fits it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Save, then go on.
    Save,
    /// Go on without saving.
    Discard,
    /// Replace the file, as long as it still holds what was shown.
    Overwrite,
    /// Replace the text in the editor. Undo brings it back.
    LoadFromDisk,
    /// Start the run.
    Start,
    /// Do nothing.
    Cancel,
}

/// What a task is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkKind {
    /// Look up which file a run would use, or whether a new name is still free. Not
    /// asked for by the person.
    Lookup,
    /// List the workflows for the start screen.
    List,
    /// Open a workflow, or load it for a run.
    Read,
    /// Save the document.
    Save,
    /// Start a run.
    Start,
}

/// A task that runs, or whose result is not adopted yet.
#[derive(Debug)]
struct Work {
    kind: WorkKind,
    task: JoinHandle<Done>,
    /// Set while a file is opened and the document stays until it is known that no
    /// other workflow has that file: what was asked for.
    opens: Option<Next>,
}

/// What a task did.
#[derive(Debug)]
enum Done {
    LookedUp(Lookup),
    /// Whether the name of a new workflow is still free.
    CheckedName(Result<(), String>),
    Listed(Vec<WorkflowInfo>, Vec<String>),
    Opened {
        /// The file that the name leads to, as in [`WorkflowEditor::file`], also
        /// when it cannot be opened.
        file: Option<PathBuf>,
        result: Result<Box<Document>, WorkflowError>,
    },
    Saved {
        /// What the file holds after a success.
        text: String,
        result: Result<(), Failure>,
    },
    /// The file was loaded, to ask before a run.
    Loaded {
        folder: PathBuf,
        text: String,
        /// What was loaded, and the models that its cost limit does not cover.
        result: Result<(LoadedWorkflow, Vec<String>), Failure>,
    },
    Started {
        /// The session that started the run.
        viewer: String,
        result: Result<(String, ActionResult), Failure>,
    },
}

/// Whether a run in `folder` would use the file of the open document.
#[derive(Debug)]
struct Lookup {
    folder: PathBuf,
    result: Result<(), String>,
}

/// Why a save or a run did not happen.
#[derive(Debug)]
enum Failure {
    /// The reason, for a person.
    Refused(String),
    /// See [`Question::Changed`].
    Changed {
        on_disk: Option<String>,
        diff: FileDiff,
        /// The text of the editor that `diff` was made for.
        text: String,
    },
}

impl From<WorkflowError> for Failure {
    fn from(e: WorkflowError) -> Self {
        Self::Refused(e.to_string())
    }
}

impl Failure {
    /// `file` holds `on_disk`, which is not what `text` was made from.
    fn changed(file: &WorkflowFile, on_disk: Option<String>, text: &str) -> Self {
        let path = file.path.display().to_string();
        let diff = file_diff(&path, on_disk.as_deref().unwrap_or_default(), text);
        let text = text.to_string();
        Self::Changed {
            on_disk,
            diff,
            text,
        }
    }
}

impl WorkflowEditor {
    /// Which document is open. It differs each time one is opened, so that a
    /// frontend can tell what it remembers of another one. Each workflow counts for
    /// itself, so with several of them take [`App::workflow_id`] as well.
    ///
    /// # Returns
    ///
    /// The number of the document that is open, or was opened last.
    #[must_use]
    pub const fn document_number(&self) -> u64 {
        self.opened
    }

    /// Whether leaving the document would lose something, so that the person is
    /// asked first: there are unsaved changes, or the file was found deleted or
    /// changed or a save failed, so that this can be the only copy.
    #[must_use]
    pub fn has_unsaved_changes(&self) -> bool {
        self.document
            .as_ref()
            .is_some_and(|document| self.maybe_only_copy || document.is_unsaved())
    }

    /// Whether quitting has to wait or to ask, also after the confirmation:
    /// not when the person chose `Discard` and changed nothing since.
    pub(super) fn must_ask_to_quit(&self) -> bool {
        self.is_committed() || self.has_changes_to_ask_about()
    }

    /// Whether there are unsaved changes that the person has not chosen to discard.
    fn has_changes_to_ask_about(&self) -> bool {
        let contents = self.document.as_ref().map(Document::contents);
        self.has_unsaved_changes() && self.discarded != contents
    }

    /// Whether `file`, spelled as [`one_spelling`] does, is open here.
    pub(super) fn has_open(&self, file: &Path) -> bool {
        self.document.is_some() && self.file.as_deref() == Some(file)
    }

    /// Whether a question is on screen, also while its answer is carried out.
    pub(super) const fn shows_question(&self) -> bool {
        self.question.is_some() || self.answering.is_some()
    }

    /// Whether nothing is open or asked, and nothing runs that was asked for.
    pub(super) fn is_empty(&self) -> bool {
        let is_idle = match self.working() {
            Some(WorkKind::Lookup | WorkKind::List) | None => true,
            Some(WorkKind::Read | WorkKind::Save | WorkKind::Start) => false,
        };
        is_idle && self.document.is_none() && !self.shows_question()
    }

    /// Go on in the main tab, which follows the selected session. What was asked for
    /// in the window and is not done yet is withdrawn: a name would lead to a file of
    /// another folder there, and a run would start in another session. A save or a
    /// start that runs goes on, and a question about the file stays. What the start
    /// screen lists is read again.
    pub(super) fn move_to_main_tab(&mut self) {
        let is_start = |it: &Option<Question>| matches!(it, Some(Question::Start { .. }));
        if is_start(&self.question) {
            // It said why that run did not start.
            self.error = None;
        }
        self.next.take_if(|next| next.is_for_window());
        self.question.take_if(|it| it.is_for_window());
        // A start that fails now would be asked about again.
        self.answering.take_if(|it| it.is_for_window());
        self.set_aside.take_if(|(it, _)| it.is_for_window());
        if let Some((_, next)) = &mut self.set_aside {
            next.take_if(|next| next.is_for_window());
        }
        if self.working() == Some(WorkKind::Read) {
            self.work = None;
            // That was agreed to for the file that is not opened now.
            self.discarded = None;
            // It would be cleared when the file is there.
            self.error.take_if(|why| why == OPENING);
        }
        // It comes into view there, which starts what is due.
        self.shown = false;
        self.found.clear();
        self.unreadable.clear();
        self.is_listed = false;
        if self.working() == Some(WorkKind::List) {
            self.work = None;
        }
    }

    /// Forget the document and all that is about it. What is counted goes on, so
    /// that no number comes again.
    fn close(&mut self) {
        *self = Self {
            asked: self.asked,
            opened: self.opened,
            ..Self::default()
        };
    }

    /// Show a draft, which is saved as `file` ([`one_spelling`]). `card` is the agent
    /// card it is about, or `None` for a draft the person asked for. Nothing may be open
    /// or done here.
    ///
    /// A draft of an agent does not come to the front, unless the person has just asked
    /// for the editor, which still counts.
    pub(super) fn adopt_draft(&mut self, document: Document, file: PathBuf, card: Option<u64>) {
        debug_assert!(self.is_empty(), "the document of a person stays");
        let (shown, raise, asked_for) = (self.shown, self.raise, self.asked_for);
        self.close();
        (self.shown, self.raise, self.asked_for) = (shown, raise, asked_for);
        self.document = Some(document);
        self.file = Some(file);
        self.card = card;
        self.has_unseen_draft = !shown;
        self.opened += 1;
    }

    /// Whether the card with this number is about the document: it is that draft, or
    /// that proposal waits for it.
    pub(super) fn is_of_card(&self, number: u64) -> bool {
        self.document.is_some() && self.card == Some(number)
            || self.proposal_number() == Some(number)
    }

    /// The number of the proposal that waits for the person.
    pub(super) fn proposal_number(&self) -> Option<u64> {
        let proposal = self.document.as_ref()?.proposal()?;
        Some(proposal.number)
    }

    /// Remember that work of this `kind` did not happen.
    const fn note_failure(&mut self, kind: WorkKind) {
        match kind {
            WorkKind::Save => self.save_has_failed = true,
            WorkKind::Lookup | WorkKind::List | WorkKind::Read | WorkKind::Start => {
                self.other_has_failed = true;
            }
        }
    }

    /// Remember that a save that was asked for has not even started.
    pub(super) const fn note_failed_save(&mut self) {
        self.note_failure(WorkKind::Save);
    }

    /// Whether something that was asked for did not happen since the last call. That is
    /// forgotten now.
    pub(super) const fn take_failure(&mut self) -> bool {
        let has_failed = self.save_has_failed || self.other_has_failed;
        self.save_has_failed = false;
        self.other_has_failed = false;
        has_failed
    }

    /// Bring the editor to the front.
    pub(super) const fn show(&mut self) {
        self.shown = true;
        self.raise = true;
    }

    /// The kind of the task that runs, if any.
    fn working(&self) -> Option<WorkKind> {
        self.work.as_ref().map(|work| work.kind)
    }

    /// Whether a task runs that must not be dropped.
    pub(crate) fn is_committed(&self) -> bool {
        matches!(self.working(), Some(WorkKind::Save | WorkKind::Start))
    }

    /// Ask `question`, instead of one that is open.
    fn ask(&mut self, question: Question) {
        self.question = Some(question);
        self.answering = None;
        self.set_aside = None;
        self.asked += 1;
        self.error = None;
    }

    /// The app goes on: ask again what quitting took the place of. One about unsaved
    /// changes is over when they were saved for the quit.
    ///
    /// `had_agreed` says whether the person had agreed to lose what is unsaved, which
    /// counted only for that quit.
    pub(super) fn ask_again_after_quit(&mut self, had_agreed: bool) {
        if had_agreed {
            self.discarded = None;
        }
        let is_over = !self.has_unsaved_changes();
        let Some((question, next)) = self.set_aside.take() else {
            return;
        };
        if self.question.is_some() {
            return;
        }
        match question {
            Question::Start { .. } => self.ask(question),
            Question::Unsaved(_) | Question::Changed { .. } if is_over => return,
            Question::Unsaved(_) | Question::Changed { .. } => {
                // It says why what was chosen there has failed, or why the quit ended.
                let error = self.error.take();
                self.ask(question);
                self.error = error;
                // A save for the quit can have used a name that was being typed.
                self.renew_difference();
            }
        }
        self.next = next;
    }

    /// Do not quit any more once this workflow is saved, or asked about: the quit
    /// concerns other workflows too now.
    pub(super) fn withdraw_quit(&mut self) {
        let is_quit = |it: &mut Question| matches!(it, Question::Unsaved(Next::Quit));
        self.next.take_if(|next| *next == Next::Quit);
        self.question.take_if(is_quit);
        self.answering.take_if(is_quit);
    }

    /// The person agrees to lose what is unsaved now, but nothing that comes later.
    pub(super) fn agree_to_discard(&mut self) {
        self.discarded = self.document.as_ref().map(Document::contents);
    }

    /// The name of the document, if it has unsaved changes.
    pub(super) fn unsaved_name(&self) -> Option<&str> {
        let document = self.document.as_ref()?;
        let is_unsaved = self.has_unsaved_changes();
        is_unsaved.then_some(document.file().name.as_str())
    }

    /// Make the difference of an open [`Question::Changed`] lead to the present
    /// text, which is what `Overwrite` writes.
    fn renew_difference(&mut self) {
        if let Some(Question::Changed { on_disk, diff }) = &mut self.question
            && let Some(document) = &self.document
        {
            let old = on_disk.as_deref().unwrap_or_default();
            *diff = file_diff(&diff.path, old, document.text());
        }
    }

    /// Whether the task has ended and waits to be adopted.
    pub(super) fn work_is_done(&self) -> bool {
        self.work
            .as_ref()
            .is_some_and(|work| work.task.is_finished())
    }

    /// Whether to look up which file a run would use: it is not known for `folder`,
    /// that of this workflow, or can have changed, and nothing else runs.
    fn lookup_due(&self, folder: &Path) -> bool {
        let on_disk = self.document.as_ref().and_then(Document::saved_text);
        let is_known = |lookup: &Lookup| lookup.folder == folder;
        self.shown
            && on_disk.is_some()
            && self.work.is_none()
            && (self.lookup_again || !self.lookup.as_ref().is_some_and(is_known))
    }

    /// Whether the housekeeping pass has something to do for the editor of a
    /// workflow in `folder`.
    pub(super) fn is_pending(&self, folder: &Path) -> bool {
        self.work.is_some() || self.lookup_due(folder)
    }

    /// Say why something did not happen, which also ends what was to follow. It
    /// does not bring the editor to the front: only a question does.
    ///
    /// When it was the answer to a question, that is asked again, with the reason.
    /// `kind` is that of the work that was asked for.
    fn refuse(&mut self, kind: WorkKind, why: String) {
        self.note_failure(kind);
        let next = self.next.take();
        match self.answering.take() {
            // The person can have asked for something else meanwhile.
            Some(Question::Unsaved(asked)) => {
                self.ask(Question::Unsaved(next.unwrap_or(asked)));
            }
            Some(question @ Question::Changed { .. }) => {
                self.next = next;
                self.ask(question);
                // `Overwrite` can have used a name that was being typed.
                self.renew_difference();
            }
            Some(question @ Question::Start { .. }) => self.ask(question),
            None => {}
        }
        self.error = Some(why);
    }

    /// Show a failure, or ask about it. What was to follow a save follows
    /// `Overwrite` too. What was to follow a start does not: the caller has
    /// dropped it, because the person has to see that nothing runs. `kind` is as for
    /// [`Self::refuse`].
    fn fail(&mut self, kind: WorkKind, failure: Failure) {
        match failure {
            Failure::Refused(why) => self.refuse(kind, why),
            Failure::Changed {
                on_disk,
                diff,
                text,
            } => {
                self.show();
                self.note_failure(kind);
                self.maybe_only_copy = true;
                // `Overwrite` saves the present text.
                self.save_again = false;
                self.ask(Question::Changed { on_disk, diff });
                if self.document.as_ref().is_some_and(|it| it.text() != text) {
                    self.renew_difference();
                }
            }
        }
    }

    /// The window is gone: only a save or a start still ends, and nothing follows
    /// it that a person would be asked about.
    pub(super) fn end_with_committed_work(&mut self) {
        self.shown = false;
        self.next = None;
        if !self.is_committed() {
            self.work = None;
        }
    }

    /// Log what a person would have to know, but never will: the window is gone.
    /// A question is only named, because it holds what the file does.
    pub(super) fn log_unseen(&self) {
        let question = match &self.question {
            Some(Question::Unsaved(_)) => Some("unsaved changes"),
            Some(Question::Changed { .. }) => Some("the file has changed on disk"),
            Some(Question::Start { .. }) => Some("whether to start a run"),
            None => None,
        };
        if question.is_none() && self.error.is_none() {
            return;
        }
        let path = self.document.as_ref().map(|it| it.file().path.display());
        tracing::warn!(
            path = path.map(tracing::field::display),
            error = self.error.as_deref(),
            question,
            "the window of a workflow was closed before its work failed"
        );
    }

    /// Record that the run in `run_session` has ended. When it is the run being
    /// started, its last event is then handled, and nothing would remove a link.
    pub(crate) fn note_run_end(&mut self, run_session: &str) {
        if self.working() == Some(WorkKind::Start) {
            self.ended_runs.push(run_session.to_string());
        }
    }
}

impl App {
    /// Show the workflow editor: the open workflow, or the start screen with
    /// the workflows found from its folder.
    pub fn open_workflow_editor(&mut self) {
        self.note_main_outcome(MainOutcome::Shown);
        self.workflow_editor.show();
        self.workflow_editor.asked_for = true;
        // Files can have come or gone since.
        self.workflow_editor.lookup_again = true;
        if self.workflow_editor.document.is_none() && !self.workflow_editor_busy() {
            self.workflow_editor.error = None;
            self.list_editable_workflows();
        }
    }

    /// Open a workflow in the editor, after asking about unsaved changes.
    ///
    /// When a window, or the main tab, has the file already, that one comes to the
    /// front, and nothing is asked or changed here. As long as other workflows are
    /// there, this one keeps its document until that is known.
    ///
    /// A failure is shown in [`WorkflowEditor::error`], with no document or the one
    /// that was open.
    ///
    /// # Arguments
    ///
    /// * `name` - its name, found as `/workflow run` finds it.
    pub fn edit_workflow(&mut self, name: String) {
        self.ask_to_leave_workflow(Next::Open(name));
    }

    /// Start a new workflow in the editor, after asking about unsaved changes.
    /// Nothing is written until it is saved. One that is open in another workflow is
    /// shown there, as with [`Self::edit_workflow`].
    ///
    /// # Arguments
    ///
    /// * `name` - its name; a name that is used where it would be saved is
    ///   refused in [`WorkflowEditor::error`].
    pub fn new_workflow(&mut self, name: String) {
        self.ask_to_leave_workflow(Next::New(name));
    }

    /// Close the open workflow, after asking about unsaved changes. The start
    /// screen takes its place.
    pub fn close_workflow_editor(&mut self) {
        self.ask_to_leave_workflow(Next::Close);
    }

    /// The question of the workflow editor that is on screen, if any. Its answer
    /// can still be carried out, unlike with [`WorkflowEditor::question`].
    #[must_use]
    pub fn workflow_question(&self) -> Option<Asked<'_>> {
        let editor = &self.workflow_editor;
        let question = editor.question.as_ref().or(editor.answering.as_ref())?;
        Some(Asked {
            question,
            is_busy: editor.question.is_none(),
            number: editor.asked,
        })
    }

    /// Whether the open workflow cannot be changed now, because a question
    /// about it or about quitting has to be answered first.
    #[must_use]
    pub const fn workflow_editor_blocked(&self) -> bool {
        self.workflow_editor.question.is_some()
            || self.quit_confirm_open
            || self.quit_workflows().is_some()
    }

    /// Change the open workflow. Why a change is refused is shown in
    /// [`WorkflowEditor::refused`] until the next one is made.
    ///
    /// Does nothing while [`Self::workflow_editor_blocked`], or while a dry run is
    /// open, which walks the present text.
    ///
    /// # Arguments
    ///
    /// * `change` - makes the change, or selects something.
    ///
    /// # Returns
    ///
    /// Whether it was made.
    pub fn change_workflow(
        &mut self,
        change: impl FnOnce(&mut Document) -> Result<(), EditError>,
    ) -> bool {
        if self.workflow_editor_blocked() {
            return false;
        }
        let editor = &mut self.workflow_editor;
        let Some(document) = editor.document.as_mut() else {
            return false;
        };
        if document.dry_run().is_some() {
            return false;
        }
        editor.refused = change(document).err().map(|e| document.explain(&e));
        editor.refused.is_none()
    }

    /// Start a dry run of the open workflow as it is on screen, with the name that
    /// is being typed. One that is open already goes on.
    ///
    /// Refused in [`WorkflowEditor::error`] when [`Self::edited_workflow_can_dry_run`]
    /// says so, and in [`WorkflowEditor::refused`] when the file cannot take that name.
    /// Any other error stays there when it starts.
    ///
    /// Does nothing while [`Self::workflow_editor_blocked`].
    pub fn start_workflow_dry_run(&mut self) {
        if !self.change_workflow(|document| document.finish_name().map(|_| ())) {
            return;
        }
        let can_start = self.edited_workflow_can_dry_run();
        let editor = &mut self.workflow_editor;
        let Some(document) = editor.document.as_mut() else {
            return;
        };
        let refused = can_start.and_then(|()| document.start_dry_run()).err();
        let before = std::mem::replace(&mut editor.dry_run_refused, refused.clone());
        if refused.is_some() || editor.error == before {
            editor.error = refused;
        }
    }

    /// Whether the open workflow can have a dry run now. Does no I/O.
    ///
    /// # Errors
    ///
    /// Why not, for a person: as [`Document::can_dry_run`], or another workflow is
    /// being opened or a run is about to start.
    pub fn edited_workflow_can_dry_run(&self) -> Result<(), String> {
        let editor = &self.workflow_editor;
        let document = editor.document.as_ref().ok_or("No workflow is open")?;
        match editor.working() {
            Some(WorkKind::Read) => {
                let opens = editor.work.as_ref().is_some_and(|it| it.opens.is_some());
                let why = if opens { OPENING } else { PREPARING };
                return Err(why.to_string());
            }
            Some(WorkKind::Start) => return Err(STARTING.to_string()),
            Some(WorkKind::Lookup | WorkKind::List | WorkKind::Save) | None => {}
        }
        document.can_dry_run()
    }

    /// Close the dry run, and go on editing where that was left.
    ///
    /// Does nothing while [`Self::workflow_editor_blocked`].
    pub fn close_workflow_dry_run(&mut self) {
        if let Some(document) = self.unblocked_workflow() {
            document.close_dry_run();
        }
    }

    /// Choose, go back or select something in the open dry run.
    ///
    /// Does nothing without one, or while [`Self::workflow_editor_blocked`].
    ///
    /// # Arguments
    ///
    /// * `change` - makes the change.
    pub fn change_workflow_dry_run(&mut self, change: impl FnOnce(&mut DryRunView)) {
        let document = self.unblocked_workflow();
        if let Some(dry_run) = document.and_then(Document::dry_run_mut) {
            change(dry_run);
        }
    }

    /// Set the value of an input for the dry runs of the open workflow. It is kept
    /// until the file is closed, and is not used by a real run.
    ///
    /// Does nothing while [`Self::workflow_editor_blocked`].
    ///
    /// # Arguments
    ///
    /// * `name` - the input. One that the workflow does not have is ignored.
    /// * `value` - what was typed.
    pub fn set_dry_run_input(&mut self, name: &str, value: String) {
        if let Some(document) = self.unblocked_workflow() {
            document.set_dry_run_input(name, value);
        }
    }

    /// The open workflow, unless [`Self::workflow_editor_blocked`].
    fn unblocked_workflow(&mut self) -> Option<&mut Document> {
        if self.workflow_editor_blocked() {
            return None;
        }
        self.workflow_editor.document.as_mut()
    }

    /// Save the open workflow, with the name that is being typed.
    ///
    /// Refused in [`WorkflowEditor::error`] while a field is unfinished, and in
    /// [`WorkflowEditor::refused`] when the file cannot take that name. When
    /// the file has changed, asks [`Question::Changed`] and writes nothing.
    /// While a save or a start runs, it is done right after that, with the text
    /// of then. Ignored while a question is open.
    pub fn save_workflow(&mut self) {
        if self.workflow_editor.question.is_some() || self.workflow_editor.document.is_none() {
            return;
        }
        if !self.finish_name_to_save() {
            return;
        }
        if self.workflow_editor.is_committed() {
            self.workflow_editor.save_again = true;
            return;
        }
        self.workflow_editor.error = None;
        // It takes the place of the task that loads the workflow for a run.
        let work = self.workflow_editor.work.as_ref();
        if work.is_some_and(|it| it.kind == WorkKind::Read && it.opens.is_none()) {
            self.workflow_editor.error = Some(STOPPED_BY_SAVE.to_string());
        }
        self.save_over_known_text();
    }

    /// Use the name that is being typed, because a person has just asked to save.
    /// False when the file cannot take it: that is shown until the next change, and
    /// the name stays typed.
    ///
    /// A save that starts later, after another one, must not do this: what was
    /// typed meanwhile can be half a name.
    fn finish_name_to_save(&mut self) -> bool {
        let Some(document) = self.workflow_editor.document.as_mut() else {
            return false;
        };
        let typed = document.typed_name();
        let typed = typed.map(|(named, text)| (named.clone(), text.to_string()));
        let Err(e) = document.finish_name() else {
            self.workflow_editor.refused = None;
            return true;
        };
        if let Some((named, text)) = typed {
            document.type_name(named, text);
        }
        let why = document.explain(&e);
        let editor = &mut self.workflow_editor;
        if editor.answering.is_some() {
            editor.refuse(WorkKind::Save, why);
        } else {
            editor.error = None;
            editor.refused = Some(why);
            editor.next = None;
        }
        false
    }

    /// Save over the text that the file was last known to hold.
    fn save_over_known_text(&mut self) {
        let saved = self.workflow_editor.document.as_ref();
        let expected = match saved.and_then(Document::saved_text) {
            Some(text) => Expected::Text(text.to_string()),
            None => Expected::Absent,
        };
        self.start_save(expected);
    }

    /// Ask whether to run the open workflow, with [`Question::Start`]. Nothing
    /// starts before [`Answer::Start`].
    ///
    /// Refused in [`WorkflowEditor::error`] when
    /// [`Self::edited_workflow_can_run`] says so. Ignored while a question or a dry
    /// run is open.
    pub fn run_edited_workflow(&mut self) {
        let editor = &self.workflow_editor;
        let document = editor.document.as_ref();
        if editor.question.is_some() || document.is_some_and(|it| it.dry_run().is_some()) {
            return;
        }
        if let Err(why) = self.edited_workflow_can_run() {
            // What waits for a save still does.
            self.workflow_editor.error = Some(why);
            return;
        }
        let Some(document) = self.workflow_editor.document.as_ref() else {
            return;
        };
        let (file, text) = (document.file().clone(), document.text().to_string());
        self.workflow_editor.error = None;
        let folder = self.workflow_folder();
        let service = Arc::new(self.workflow_service());
        self.start_workflow_work(WorkKind::Read, async move {
            Done::Loaded {
                folder,
                result: load_to_ask(&service, file, text.clone()).await,
                text,
            }
        });
    }

    /// Whether the open workflow can run now. Does no I/O.
    ///
    /// # Errors
    ///
    /// Why not, for a person: as [`Document::can_run`], or a run in the folder of
    /// this workflow would not use this same file.
    pub fn edited_workflow_can_run(&self) -> Result<(), String> {
        let editor = &self.workflow_editor;
        let document = editor.document.as_ref().ok_or("No workflow is open")?;
        if editor.work.as_ref().is_some_and(|it| it.opens.is_some()) {
            return Err(OPENING.to_string());
        }
        match editor.working() {
            Some(WorkKind::Save) => return Err(SAVING.to_string()),
            Some(WorkKind::Start) => return Err(STARTING.to_string()),
            Some(WorkKind::Lookup | WorkKind::List | WorkKind::Read) | None => {}
        }
        document.can_run()?;
        match &editor.lookup {
            Some(lookup) if lookup.folder == self.workflow_folder() => lookup.result.clone(),
            Some(_) | None => Err("Looking up which file a run would use".to_string()),
        }
    }

    /// Whether the editor does something that was asked for, or its result is
    /// not adopted yet.
    #[must_use]
    pub fn workflow_editor_busy(&self) -> bool {
        match self.workflow_editor.working() {
            Some(WorkKind::List | WorkKind::Read | WorkKind::Save | WorkKind::Start) => true,
            Some(WorkKind::Lookup) | None => false,
        }
    }

    /// Whether what the editor shows is still being read. While the start screen
    /// reads its workflows again, those that it knows can be used.
    #[must_use]
    pub fn workflow_editor_reading(&self) -> bool {
        let is_listed = self.workflow_editor.is_listed;
        match self.workflow_editor.working() {
            Some(WorkKind::List) => !is_listed,
            Some(WorkKind::Read | WorkKind::Save | WorkKind::Start) => true,
            Some(WorkKind::Lookup) | None => false,
        }
    }

    /// Answer the question of the workflow editor. An answer that the question
    /// does not offer leaves it open. So does one that cannot be carried out:
    /// [`WorkflowEditor::error`] says why.
    ///
    /// # Arguments
    ///
    /// * `answer` - what the person chose.
    pub fn answer_workflow_question(&mut self, answer: Answer) {
        let Some(question) = self.workflow_editor.question.take() else {
            return;
        };
        self.workflow_editor.error = None;
        match (question, answer) {
            (_, Answer::Cancel) => self.workflow_editor.next = None,
            (Question::Unsaved(next), Answer::Save) => {
                self.workflow_editor.answering = Some(Question::Unsaved(next.clone()));
                self.save_workflow();
                // Not when it was refused at once.
                if self.workflow_editor.is_committed() {
                    self.workflow_editor.next = Some(next);
                }
            }
            (Question::Unsaved(next), Answer::Discard) => {
                self.workflow_editor.agree_to_discard();
                self.go_on_from_workflow(next);
            }
            (Question::Changed { on_disk, diff }, Answer::Overwrite) => {
                let expected = on_disk.clone().map_or(Expected::Absent, Expected::Text);
                self.workflow_editor.answering = Some(Question::Changed { on_disk, diff });
                if self.finish_name_to_save() {
                    self.start_save(expected);
                }
            }
            (Question::Changed { on_disk, diff }, Answer::LoadFromDisk) => {
                if let Err(why) = self.load_workflow_from_disk(on_disk.as_deref()) {
                    // `Overwrite` is still possible.
                    self.workflow_editor
                        .ask(Question::Changed { on_disk, diff });
                    self.workflow_editor.error = Some(why);
                }
            }
            (
                Question::Start {
                    loaded,
                    inputs,
                    unpriced,
                },
                Answer::Start,
            ) => {
                self.start_edited_workflow(loaded, inputs, unpriced);
            }
            (
                question @ Question::Unsaved(_),
                Answer::Overwrite | Answer::LoadFromDisk | Answer::Start,
            )
            | (
                question @ Question::Changed { .. },
                Answer::Save | Answer::Discard | Answer::Start,
            )
            | (
                question @ Question::Start { .. },
                Answer::Save | Answer::Discard | Answer::Overwrite | Answer::LoadFromDisk,
            ) => self.workflow_editor.question = Some(question),
        }
        if !self.workflow_editor.is_committed() {
            self.workflow_editor.answering = None;
        }
    }

    /// [`Self::leave_workflow`], because a person has just asked for `next`.
    pub(super) fn ask_to_leave_workflow(&mut self, next: Next) {
        if self.is_looked_for_first(&next) {
            // Which window shows it is not known yet. For who asked in the window of
            // a session it is the main one until then.
            self.note_main_outcome(MainOutcome::Shown);
            self.leave_workflow(next);
            return;
        }
        self.leave_workflow(next);
        // Not when the file is closed, or there is nothing to say.
        self.workflow_editor.asked_for = self.workflow_editor.raise;
        if self.workflow_editor.raise {
            self.note_main_outcome(MainOutcome::Shown);
        }
    }

    /// Whether `next` opens a file that another workflow can have open, so that the
    /// document is not left before that is known.
    fn is_looked_for_first(&self, next: &Next) -> bool {
        match next {
            Next::Open(_) | Next::New(_) => self.has_several_workflows(),
            Next::Close | Next::CloseWindow | Next::Quit => false,
        }
    }

    /// Do `next`, which leaves the open document: at once, once a running save
    /// or start is done, or after asking about unsaved changes.
    pub(super) fn leave_workflow(&mut self, next: Next) {
        let is_looked_for = self.is_looked_for_first(&next);
        let editor = &mut self.workflow_editor;
        if editor.is_committed() {
            if !is_looked_for {
                editor.show();
            }
            editor.next = Some(next);
            return;
        }
        editor.discarded = None;
        if is_looked_for {
            // It asks once the file is known not to be open elsewhere.
            self.go_on_from_workflow(next);
            return;
        }
        self.leave_idle_workflow(next);
    }

    /// Do `next`, after asking about changes that the person has not chosen to
    /// discard. No save or start runs.
    fn leave_idle_workflow(&mut self, next: Next) {
        let editor = &mut self.workflow_editor;
        editor.next = None;
        if editor.has_unsaved_changes() {
            // One question at a time.
            self.stop_quit();
            let editor = &mut self.workflow_editor;
            // That of a question which came back, and is replaced now.
            editor.next = None;
            editor.show();
            // What is read for this document would ask something else.
            editor.work = None;
            editor.ask(Question::Unsaved(next));
            return;
        }
        self.go_on_from_workflow(next);
    }

    /// Do `next` without asking.
    fn go_on_from_workflow(&mut self, next: Next) {
        let (name, is_new) = match next {
            // The app can go on after all, so the document stays.
            Next::Quit => return self.go_on_to_quit(),
            Next::Close => {
                self.workflow_editor.close();
                return;
            }
            Next::CloseWindow => {
                self.workflow_editor.close();
                self.workflow_editor.window_is_closed = true;
                return;
            }
            Next::Open(ref name) => (name.clone(), false),
            Next::New(ref name) => (name.clone(), true),
        };
        let opens = self.is_looked_for_first(&next).then_some(next);
        if opens.is_none() {
            self.workflow_editor.close();
            self.workflow_editor.show();
        }
        let service = Arc::new(self.workflow_service());
        self.start_workflow_work(WorkKind::Read, async move {
            let opened = blocking(&service, move |service| {
                let result = open(service, &name, is_new);
                let file = match &result {
                    Ok(document) => Some(document.file().path.clone()),
                    Err(_) => path_of(service, &name, is_new),
                };
                (file.map(|path| one_spelling(&path)), result)
            });
            let (file, result) = opened.await.unwrap_or_else(|e| (None, Err(e)));
            Done::Opened { file, result }
        });
        if let Some(work) = self.workflow_editor.work.as_mut() {
            work.opens = opens;
        }
    }

    /// Look up whether the name of the open workflow, which was never saved, is still
    /// free. When it is not, [`WorkflowEditor::error`] says so. Saving asks in any case
    /// before it replaces a file.
    pub(super) fn check_new_name_again(&mut self) {
        let Some(document) = self.workflow_editor.document.as_ref() else {
            return;
        };
        let name = document.file().name.clone();
        let service = Arc::new(self.workflow_service());
        self.start_workflow_work(WorkKind::Lookup, async move {
            let free = blocking(&service, move |service| service.new_file(&name)).await;
            let free = free.and_then(|free| free).map(|_| ());
            Done::CheckedName(free.map_err(|e| e.to_string()))
        });
    }

    /// Show the document that was read, unless another workflow has its `file`:
    /// then that one comes to the front, and nothing is changed here. Two can have
    /// opened it at once, so this is where it is decided, whatever was known before.
    ///
    /// # Arguments
    ///
    /// * `opens` - what was asked for, when the present document still has to be
    ///   left for it.
    fn adopt_opened_workflow(
        &mut self,
        file: Option<PathBuf>,
        result: Result<Box<Document>, WorkflowError>,
        opens: Option<Next>,
    ) {
        let elsewhere = file.as_deref().and_then(|it| self.other_workflow_with(it));
        if let Some(id) = elsewhere {
            self.workflow_editor.discarded = None;
            self.bring_workflow_to_front(id, WorkflowSide::Edit);
            if self.workflow_editor.document.is_none() {
                self.list_editable_workflows();
            }
            return;
        }
        let editor = &mut self.workflow_editor;
        if let Some(next) = opens {
            if result.is_ok() && editor.has_changes_to_ask_about() {
                self.leave_idle_workflow(next);
                self.workflow_editor.asked_for = true;
                return;
            }
            if result.is_ok() {
                editor.close();
            }
            editor.show();
            editor.asked_for = true;
        }
        match result {
            Ok(document) => {
                editor.document = Some(*document);
                editor.file = file;
                editor.opened += 1;
            }
            Err(e) => {
                editor.discarded = None;
                editor.error = Some(e.to_string());
                if editor.document.is_none() {
                    self.list_editable_workflows();
                }
            }
        }
    }

    /// Let the current workflow ask nothing while the app asks about quitting: its
    /// question waits, with its inputs, and what is being read is dropped.
    pub(super) fn set_workflow_aside_to_quit(&mut self) {
        let editor = &mut self.workflow_editor;
        if let Some(question) = editor.question.take() {
            editor.set_aside = Some((question, editor.next.take()));
        }
        if editor.working() == Some(WorkKind::Read) {
            editor.work = None;
            editor.error = Some(STOPPED_BY_QUIT.to_string());
            if editor.document.is_none() {
                self.list_editable_workflows();
            }
        }
    }

    /// Say whether the editor is on screen. Files can have come or gone while it
    /// was not, so what it shows about them is then read again.
    pub(super) fn note_workflow_editor_shown(&mut self, is_shown: bool) {
        let was_shown = std::mem::replace(&mut self.workflow_editor.shown, is_shown);
        self.workflow_editor.has_unseen_draft &= !is_shown;
        if was_shown || !is_shown {
            return;
        }
        self.workflow_editor.lookup_again = true;
        // A window that is only drawn has no runtime, and nothing to read with.
        if self.workflow_editor.document.is_none()
            && !self.workflow_editor_busy()
            && tokio::runtime::Handle::try_current().is_ok()
        {
            self.list_editable_workflows();
        }
    }

    /// Read which workflows the start screen offers.
    fn list_editable_workflows(&mut self) {
        let service = Arc::new(self.workflow_service());
        self.start_workflow_work(WorkKind::List, async move {
            match blocking(&service, WorkflowService::list).await {
                Ok((found, unreadable)) => Done::Listed(found, unreadable),
                Err(e) => Done::Listed(Vec::new(), vec![e.to_string()]),
            }
        });
    }

    /// Save the present text over `expected`.
    fn start_save(&mut self, expected: Expected) {
        if self.workflow_editor.is_committed() {
            return;
        }
        let Some(document) = self.workflow_editor.document.as_mut() else {
            return;
        };
        if let Err(why) = document.can_save() {
            self.workflow_editor.refuse(WorkKind::Save, why);
            return;
        }
        // So that undo can stop at the text that is saved.
        document.end_typing();
        let (file, text) = (document.file().clone(), document.text().to_string());
        let service = Arc::new(self.workflow_service());
        // It takes the place of the task that opens another file, which is opened
        // after it.
        let work = self.workflow_editor.work.as_mut();
        if let Some(opens) = work.and_then(|work| work.opens.take()) {
            self.workflow_editor.next = Some(opens);
        }
        self.start_workflow_work(WorkKind::Save, async move {
            let to_save = text.clone();
            let saved = blocking(&service, move |_| {
                match save_file(&file, &to_save, &expected)? {
                    Saved::Written => Ok(()),
                    Saved::Changed { on_disk } => Err(Failure::changed(&file, on_disk, &to_save)),
                }
            });
            let result = saved.await.unwrap_or_else(|e| Err(e.into()));
            Done::Saved { text, result }
        });
    }

    /// Replace the text in the editor with `on_disk`, which the file holds.
    fn load_workflow_from_disk(&mut self, on_disk: Option<&str>) -> Result<(), String> {
        let Some(document) = self.workflow_editor.document.as_mut() else {
            return Ok(());
        };
        let Some(text) = on_disk else {
            return Err("The file was deleted, so there is nothing to load.".to_string());
        };
        let path = document.file().path.clone();
        let refused = |source| WorkflowError::Parse { path, source }.to_string();
        if let Err(source) = Workflow::parse(text) {
            return Err(refused(source));
        }
        // So that undo brings back a name that is half typed. One that cannot be
        // used was shown with the question ([`Document::left_out`]).
        let _ = document.finish_name(); // INTENTIONAL: see above
        document.replace_text(text.to_string()).map_err(refused)?;
        document.mark_saved(text.to_string());
        self.workflow_editor.maybe_only_copy = false;
        // That was about the text of before.
        self.workflow_editor.refused = None;
        // Nothing was saved, so what was to follow a save does not.
        self.workflow_editor.next = None;
        Ok(())
    }

    /// Start the run that the person agreed to.
    fn start_edited_workflow(
        &mut self,
        loaded: LoadedWorkflow,
        inputs: BTreeMap<String, String>,
        unpriced: Vec<String>,
    ) {
        let given = given_inputs(&loaded.workflow, &inputs);
        let resolved = resolve_inputs(&loaded.workflow, given.clone());
        let source = loaded.source.clone();
        // It is asked again when something is in the way.
        self.workflow_editor.answering = Some(Question::Start {
            loaded,
            inputs,
            unpriced,
        });
        if self.workflow_editor.start_folder != self.workflow_folder() {
            let why = format!("{OTHER_FOLDER} {CANCEL_AND_RUN_AGAIN}");
            self.workflow_editor.refuse(WorkKind::Start, why);
            return;
        }
        let document = self.workflow_editor.document.as_ref();
        if document.is_some_and(|it| it.text() != source) {
            let why = format!("{EDITED} {CANCEL_AND_RUN_AGAIN}");
            self.workflow_editor.refuse(WorkKind::Start, why);
            return;
        }
        if let Err(why) = self.edited_workflow_can_run() {
            self.workflow_editor.refuse(WorkKind::Start, why);
            return;
        }
        if let Err(e) = resolved {
            self.workflow_editor.refuse(WorkKind::Start, e.to_string());
            return;
        }
        let Some(document) = self.workflow_editor.document.as_ref() else {
            return;
        };
        let file = document.file().clone();
        // The permission prompts of the steps need a session to be shown in.
        // A typed command has one; a press need not.
        let starter = match self.ensure_workflow_session() {
            Ok(session) => session,
            Err(why) => {
                self.workflow_editor
                    .refuse(WorkKind::Start, why.to_string());
                return;
            }
        };
        let service = Arc::new(self.workflow_service());
        self.workflow_editor.ended_runs.clear();
        self.start_workflow_work(WorkKind::Start, async move {
            let result = start(&service, file, source, given, &starter).await;
            Done::Started {
                viewer: starter,
                result,
            }
        });
    }

    /// Run `work` in the background, instead of what is being read.
    fn start_workflow_work(
        &mut self,
        kind: WorkKind,
        work: impl Future<Output = Done> + Send + 'static,
    ) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::error!("the workflow editor was used outside the runtime");
            let why = "The app cannot work with files now.";
            self.workflow_editor.refuse(kind, why.to_string());
            return;
        };
        let task = runtime.spawn(work);
        let opens = None;
        self.workflow_editor.work = Some(Work { kind, task, opens });
    }

    /// Adopt what the editor's task did if it has ended.
    ///
    /// # Returns
    ///
    /// Whether it had.
    pub(super) async fn adopt_ended_workflow_work(&mut self) -> bool {
        let finished = |work: &mut Work| work.task.is_finished();
        let Some(work) = self.workflow_editor.work.take_if(finished) else {
            return false;
        };
        match work.task.await {
            Ok(done) => self.adopt_workflow_work(done, work.opens),
            Err(e) => {
                tracing::error!(error = %e, "a task of the workflow editor died");
                self.workflow_editor.save_again = false;
                self.workflow_editor.maybe_only_copy |= work.kind == WorkKind::Save;
                let why = "The work stopped unexpectedly. The file may have changed.";
                self.workflow_editor.refuse(work.kind, why.to_string());
            }
        }
        true
    }

    /// Adopt what the editor's task did, and look up which file a run would use
    /// when that is not known. Called from the housekeeping pass.
    pub(super) async fn poll_workflow_editor(&mut self) {
        // A question that came up meanwhile stops the quit.
        let asks_to_quit =
            self.quit_confirm_open || self.quit_workflows().is_some_and(|it| !it.is_saving);
        if self.adopt_ended_workflow_work().await
            && self.workflow_editor.question.is_some()
            && asks_to_quit
        {
            self.stop_quit();
        }
        if !self.workflow_editor.lookup_due(&self.workflow_folder())
            || tokio::runtime::Handle::try_current().is_err()
        {
            return;
        }
        let Some(document) = self.workflow_editor.document.as_ref() else {
            return;
        };
        let (file, folder) = (document.file().clone(), self.workflow_folder());
        let service = Arc::new(self.workflow_service());
        self.start_workflow_work(WorkKind::Lookup, async move {
            let found = blocking(&service, move |service| service.finds_file(&file)).await;
            let result = found.and_then(|found| found).map_err(|e| e.to_string());
            Done::LookedUp(Lookup { folder, result })
        });
    }

    /// Take over what a task did. The document is still the one it was for:
    /// opening another drops a task that reads, and waits for any other.
    ///
    /// `opens` is that of the [`Work`].
    fn adopt_workflow_work(&mut self, done: Done, opens: Option<Next>) {
        let editor = &mut self.workflow_editor;
        // Why Run was refused meanwhile; that is over.
        let is_over =
            |why: &mut String| [SAVING, STARTING, OPENING, PREPARING].contains(&why.as_str());
        editor.error.take_if(is_over);
        match done {
            Done::LookedUp(lookup) => {
                editor.lookup = Some(lookup);
                editor.lookup_again = false;
            }
            Done::CheckedName(free) => {
                if let Err(why) = free {
                    editor.error = Some(why);
                }
            }
            Done::Listed(found, unreadable) => {
                editor.found = found;
                editor.is_listed = true;
                editor.unreadable = unreadable;
            }
            Done::Opened { file, result } => self.adopt_opened_workflow(file, result, opens),
            Done::Saved { text, result } => {
                if let Err(failure) = result {
                    editor.save_again = false;
                    // Whatever the reason, the file can hold anything now.
                    editor.maybe_only_copy = true;
                    editor.fail(WorkKind::Save, failure);
                    return;
                }
                editor.maybe_only_copy = false;
                editor.save_has_failed = false;
                editor.answering = None;
                if let Some(document) = editor.document.as_mut() {
                    document.mark_saved(text);
                }
                // A new file can be found only now.
                editor.lookup_again = true;
                self.after_workflow_work();
            }
            Done::Loaded {
                folder,
                text,
                result,
            } => {
                // The file holds what was loaded, which was the saved text.
                if result.is_ok() {
                    editor.maybe_only_copy = false;
                }
                let is_current = editor.document.as_ref().is_some_and(|d| d.text() == text);
                let in_the_way = if folder != self.workflow_folder() {
                    Err(format!("{OTHER_FOLDER} {RUN_AGAIN}"))
                } else if let Err(why) = self.edited_workflow_can_run() {
                    Err(why)
                } else if !is_current {
                    Err(format!("{EDITED} {RUN_AGAIN}"))
                } else {
                    Ok(())
                };
                let editor = &mut self.workflow_editor;
                if let Err(why) = in_the_way {
                    editor.refuse(WorkKind::Start, why);
                    return;
                }
                match result {
                    Ok((loaded, unpriced)) => {
                        let defaults = loaded.workflow.inputs.iter().filter_map(|(name, input)| {
                            Some((name.clone(), input.default.clone()?))
                        });
                        let inputs = defaults.collect();
                        editor.show();
                        editor.start_folder = folder;
                        editor.ask(Question::Start {
                            loaded,
                            inputs,
                            unpriced,
                        });
                    }
                    Err(failure) => editor.fail(WorkKind::Start, failure),
                }
            }
            Done::Started { viewer, result } => {
                let (run_id, result) = match result {
                    Ok(started) => {
                        editor.answering = None;
                        started
                    }
                    Err(failure) => {
                        editor.next = None;
                        editor.fail(WorkKind::Start, failure);
                        return self.after_workflow_work();
                    }
                };
                match result {
                    ActionResult::Continued(_, run)
                        if editor.ended_runs.contains(&run.run_session_id) => {}
                    ActionResult::Continued(handle, run) => {
                        let service = self.workflow_service();
                        self.link_workflow_run(service, handle, *run, &viewer);
                    }
                    ActionResult::Done | ActionResult::Stopped => {}
                }
                self.push_log_no_agent(
                    LogLevel::Info,
                    format!("workflow: started run `{run_id}` from the editor"),
                );
                self.open_workflow_pane(Some(run_id));
                self.after_workflow_work();
            }
        }
    }

    /// Do what waited for a save or a start: first another save, then what
    /// leaves the document. Asks again when the person has typed since.
    fn after_workflow_work(&mut self) {
        if std::mem::take(&mut self.workflow_editor.save_again) {
            self.save_over_known_text();
            // `next` waits for it, or was dropped when it was refused.
            return;
        }
        if let Some(next) = self.workflow_editor.next.take() {
            self.leave_workflow(next);
        }
    }
}

/// Open the workflow `name`, or make a new one of that name.
fn open(
    service: &WorkflowService,
    name: &str,
    is_new: bool,
) -> Result<Box<Document>, WorkflowError> {
    if is_new {
        let file = service.new_file(name)?;
        return Ok(Box::new(Document::create(file, service.agent_names())));
    }
    let (file, text) = service.open_file(name)?;
    let path = file.path.clone();
    Document::open(file, text, service.agent_names())
        .map(Box::new)
        .map_err(|source| WorkflowError::Parse { path, source })
}

/// Where the workflow `name` is, or would be, although [`open`] has refused it. It
/// can be open all the same: not saved yet, deleted or broken on disk since, or
/// saved when a new one of that name was asked for.
pub(super) fn path_of(service: &WorkflowService, name: &str, is_new: bool) -> Option<PathBuf> {
    let free = || service.new_file(name).ok().map(|file| file.path);
    let found = || match service.open_file(name) {
        // One of the user is no obstacle for a new one.
        Ok((file, _)) => (!is_new || file.scope == Scope::Project).then_some(file.path),
        Err(WorkflowError::Io { path, .. }) => Some(path),
        Err(_) => None,
    };
    if is_new {
        free().or_else(found)
    } else {
        found().or_else(free)
    }
}

/// `path` in the one spelling that every name and link of the file leads to. What
/// does not exist yet, such as a new file, is added to that of its folder.
pub(super) fn one_spelling(path: &Path) -> PathBuf {
    let mut folders = path.ancestors();
    let existing = folders.find_map(|folder| {
        let rest = path.strip_prefix(folder).ok()?;
        Some((folder.canonicalize().ok()?, rest))
    });
    existing.map_or_else(
        || path.to_path_buf(),
        |(folder, rest)| folder.components().chain(rest.components()).collect(),
    )
}

/// Load `file` for a run, provided that it still holds `text`.
async fn load_for_run(
    service: &Arc<WorkflowService>,
    file: WorkflowFile,
    text: String,
) -> Result<LoadedWorkflow, Failure> {
    let loaded = blocking(service, move |service| {
        service.load_file(&file, &text).map_err(|e| {
            match read_file(&file) {
                Ok(on_disk) if on_disk.as_ref() != Some(&text) => {
                    Failure::changed(&file, on_disk, &text)
                }
                // The first error says more.
                Ok(_) | Err(_) => e.into(),
            }
        })
    });
    loaded.await?
}

/// [`load_for_run`] with what the person is told beside it: with a cost limit, the
/// models that have no known price.
async fn load_to_ask(
    service: &Arc<WorkflowService>,
    file: WorkflowFile,
    text: String,
) -> Result<(LoadedWorkflow, Vec<String>), Failure> {
    let loaded = load_for_run(service, file, text).await?;
    if loaded.workflow.limits.cost_usd.is_none() {
        return Ok((loaded, Vec::new()));
    }
    let with_models = blocking(service, move |service| {
        let unpriced = service.unpriced_in(&loaded);
        (loaded, unpriced)
    });
    Ok(with_models.await?)
}

/// Start a run of `text`, which the person agreed to.
///
/// # Returns
///
/// The run's id, and what is needed to follow it.
async fn start(
    service: &Arc<WorkflowService>,
    file: WorkflowFile,
    text: String,
    inputs: BTreeMap<String, String>,
    starter: &str,
) -> Result<(String, ActionResult), Failure> {
    let loaded = load_for_run(service, file, text).await?;
    let handle = service
        .start(&loaded, inputs, Some(starter), PromptMode::Ask)
        .await?;
    let run_id = handle.run_id.clone();
    Ok((run_id, continued(service, handle).await))
}

/// The inputs that have a value. An empty field of a required input is none.
fn given_inputs(
    workflow: &Workflow,
    inputs: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let is_required = |name| {
        workflow
            .inputs
            .get(name)
            .is_some_and(|input| input.required)
    };
    inputs
        .iter()
        .filter(|(name, value)| !(value.is_empty() && is_required(*name)))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}
