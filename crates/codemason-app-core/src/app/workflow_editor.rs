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
//! timer or automation may call them.
//!
//! Dependencies: [`crate::workflow_editor`] (the document),
//! `codemason_agent::workflow` (files and runs), [`crate::diff_view`].

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use codemason_agent::workflow::{
    Expected, LoadedWorkflow, PromptMode, Saved, WorkflowError, WorkflowFile, WorkflowInfo,
    WorkflowService, read_file, save_file,
};
use codemason_workflow::{Workflow, resolve_inputs};
use tokio::task::JoinHandle;

use super::App;
use super::workflow_pane::{blocking, continued};
use crate::app::state::LogLevel;
use crate::diff_view::{FileDiff, file_diff};
use crate::workflow_editor::Document;
use crate::workflow_pane::ActionResult;

/// The state of the workflow editor.
#[derive(Debug, Default)]
pub struct WorkflowEditor {
    /// Whether the pane is open.
    pub shown: bool,
    /// Set to bring the pane to the front; the frontend clears it.
    pub raise: bool,
    /// The open workflow. Without one the pane is a start screen.
    pub document: Option<Document>,
    /// The workflows that the start screen offers.
    pub found: Vec<WorkflowInfo>,
    /// One line for each file that the start screen cannot offer.
    pub unreadable: Vec<String>,
    /// What the person is asked. Answer it with
    /// [`App::answer_workflow_question`].
    pub question: Option<Question>,
    /// Why the last request failed, for a person.
    pub error: Option<String>,
    /// The task that runs, or whose result is not adopted yet.
    work: Option<Work>,
    /// What to do once the document is saved.
    next: Option<Next>,
    /// Which file a run would use, as last looked up.
    lookup: Option<Lookup>,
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
    },
}

/// What leaves the open document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    /// Close the editor.
    Close,
    /// Open the workflow of this name.
    Open(String),
    /// Make a workflow of this name.
    New(String),
    /// Quit the app.
    Quit,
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
    /// Look up which file a run would use. Not asked for by the person.
    Lookup,
    /// Read files.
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
}

/// What a task did.
#[derive(Debug)]
enum Done {
    LookedUp(Lookup),
    Listed(Vec<WorkflowInfo>, Vec<String>),
    Opened(Result<Box<Document>, WorkflowError>),
    Saved {
        /// What the file holds after a success.
        text: String,
        result: Result<(), Failure>,
    },
    /// The file was loaded, to ask before a run.
    Loaded {
        folder: PathBuf,
        text: String,
        result: Result<LoadedWorkflow, Failure>,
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
        Self::Changed { on_disk, diff }
    }
}

impl WorkflowEditor {
    /// Bring the pane to the front, open or not.
    const fn show(&mut self) {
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

    /// Show why something did not happen, which also ends what was to follow.
    fn refuse(&mut self, why: String) {
        self.show();
        self.error = Some(why);
        self.next = None;
    }

    /// Show a failure, or ask about it. What was to follow a save follows
    /// `Overwrite` too.
    fn fail(&mut self, failure: Failure) {
        match failure {
            Failure::Refused(why) => self.refuse(why),
            Failure::Changed { on_disk, diff } => {
                self.show();
                self.question = Some(Question::Changed { on_disk, diff });
            }
        }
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
    /// the workflows found from the focused session's folder.
    pub fn open_workflow_editor(&mut self) {
        self.workflow_editor.show();
        // Files can have come or gone since.
        self.workflow_editor.lookup = None;
        if self.workflow_editor.document.is_none() && !self.workflow_editor_busy() {
            self.workflow_editor.error = None;
            self.list_editable_workflows();
        }
    }

    /// Open a workflow in the editor, after asking about unsaved changes.
    ///
    /// A failure is shown in [`WorkflowEditor::error`], with no document.
    ///
    /// # Arguments
    ///
    /// * `name` - its name, found as `/workflow run` finds it.
    pub fn edit_workflow(&mut self, name: String) {
        self.leave_workflow(Next::Open(name));
    }

    /// Start a new workflow in the editor, after asking about unsaved changes.
    /// Nothing is written until it is saved.
    ///
    /// # Arguments
    ///
    /// * `name` - its name; a name that is used where it would be saved is
    ///   refused in [`WorkflowEditor::error`].
    pub fn new_workflow(&mut self, name: String) {
        self.leave_workflow(Next::New(name));
    }

    /// Close the workflow editor, after asking about unsaved changes.
    pub fn close_workflow_editor(&mut self) {
        self.leave_workflow(Next::Close);
    }

    /// Save the open workflow.
    ///
    /// Refused in [`WorkflowEditor::error`] while a field is unfinished. When
    /// the file has changed, asks [`Question::Changed`] and writes nothing.
    /// Ignored while a question is open or a save already runs.
    pub fn save_workflow(&mut self) {
        if self.workflow_editor.question.is_some() {
            return;
        }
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
    /// [`Self::edited_workflow_can_run`] says so. Ignored while a question is
    /// open.
    pub fn run_edited_workflow(&mut self) {
        if self.workflow_editor.question.is_some() {
            return;
        }
        if let Err(why) = self.edited_workflow_can_run() {
            self.workflow_editor.refuse(why);
            return;
        }
        let Some(document) = self.workflow_editor.document.as_ref() else {
            return;
        };
        let (file, text) = (document.file().clone(), document.text().to_string());
        self.workflow_editor.error = None;
        let folder = self.branch_directory();
        let service = Arc::new(self.workflow_service());
        self.start_workflow_work(WorkKind::Read, async move {
            Done::Loaded {
                folder,
                result: load_for_run(&service, file, text.clone()).await,
                text,
            }
        });
    }

    /// Whether the open workflow can run now. Does no I/O.
    ///
    /// # Errors
    ///
    /// Why not, for a person: as [`Document::can_run`], or a run in the focused
    /// session's folder would not use this same file.
    pub fn edited_workflow_can_run(&self) -> Result<(), String> {
        let editor = &self.workflow_editor;
        let document = editor.document.as_ref().ok_or("No workflow is open")?;
        match editor.working() {
            Some(WorkKind::Save) => return Err("The workflow is being saved".to_string()),
            Some(WorkKind::Start) => return Err("A run is being started".to_string()),
            Some(WorkKind::Lookup | WorkKind::Read) | None => {}
        }
        document.can_run()?;
        match &editor.lookup {
            Some(lookup) if lookup.folder == self.branch_directory() => lookup.result.clone(),
            Some(_) | None => Err("Looking up which file a run would use".to_string()),
        }
    }

    /// Whether the editor does something that was asked for, or its result is
    /// not adopted yet.
    #[must_use]
    pub fn workflow_editor_busy(&self) -> bool {
        match self.workflow_editor.working() {
            Some(WorkKind::Read | WorkKind::Save | WorkKind::Start) => true,
            Some(WorkKind::Lookup) | None => false,
        }
    }

    /// Answer the question of the workflow editor. An answer that the question
    /// does not offer leaves it open.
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
                self.save_workflow();
                // Not when it was refused at once.
                if self.workflow_editor.is_committed() {
                    self.workflow_editor.next = Some(next);
                }
            }
            (Question::Unsaved(next), Answer::Discard) => self.go_on_from_workflow(next),
            (Question::Changed { on_disk, .. }, Answer::Overwrite) => {
                self.start_save(on_disk.map_or(Expected::Absent, Expected::Text));
            }
            (Question::Changed { on_disk, diff }, Answer::LoadFromDisk) => {
                if let Err(why) = self.load_workflow_from_disk(on_disk.as_deref()) {
                    // `Overwrite` is still possible.
                    self.workflow_editor.question = Some(Question::Changed { on_disk, diff });
                    self.workflow_editor.error = Some(why);
                }
            }
            (Question::Start { loaded, inputs }, Answer::Start) => {
                self.start_edited_workflow(loaded, inputs);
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
    }

    /// Do `next`, which leaves the open document: at once, once a running save
    /// or start is done, or after asking about unsaved changes.
    pub(super) fn leave_workflow(&mut self, next: Next) {
        let editor = &mut self.workflow_editor;
        if editor.is_committed() {
            editor.show();
            editor.next = Some(next);
            return;
        }
        editor.next = None;
        if editor.document.as_ref().is_some_and(Document::is_unsaved) {
            editor.show();
            // What is read for this document would ask something else.
            editor.work = None;
            editor.question = Some(Question::Unsaved(next));
            return;
        }
        self.go_on_from_workflow(next);
    }

    /// Do `next` without asking.
    fn go_on_from_workflow(&mut self, next: Next) {
        let (name, is_new) = match next {
            // The app can go on after all, so the document stays.
            Next::Quit => return self.open_quit_confirmation(),
            Next::Close => {
                *self.workflow_editor = WorkflowEditor::default();
                return;
            }
            Next::Open(name) => (name, false),
            Next::New(name) => (name, true),
        };
        *self.workflow_editor = WorkflowEditor::default();
        self.workflow_editor.show();
        let service = Arc::new(self.workflow_service());
        self.start_workflow_work(WorkKind::Read, async move {
            let opened = blocking(&service, move |service| open(service, &name, is_new)).await;
            Done::Opened(opened.and_then(|opened| opened))
        });
    }

    /// Read which workflows the start screen offers.
    fn list_editable_workflows(&mut self) {
        let service = Arc::new(self.workflow_service());
        self.start_workflow_work(WorkKind::Read, async move {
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
            self.workflow_editor.refuse(why);
            return;
        }
        // So that undo can stop at the text that is saved.
        document.end_typing();
        let (file, text) = (document.file().clone(), document.text().to_string());
        self.workflow_editor.error = None;
        let service = Arc::new(self.workflow_service());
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
        if let Err(source) = document.replace_text(text.to_string()) {
            let path = document.file().path.clone();
            return Err(WorkflowError::Parse { path, source }.to_string());
        }
        document.mark_saved(text.to_string());
        // Nothing was saved, so what was to follow a save does not.
        self.workflow_editor.next = None;
        Ok(())
    }

    /// Start the run that the person agreed to.
    fn start_edited_workflow(&mut self, loaded: LoadedWorkflow, inputs: BTreeMap<String, String>) {
        if self.workflow_editor.start_folder != self.branch_directory() {
            let why = "Another folder has the focus now, so nothing was started. Press Run again.";
            self.workflow_editor.refuse(why.to_string());
            return;
        }
        if let Err(why) = self.edited_workflow_can_run() {
            self.workflow_editor.refuse(why);
            return;
        }
        let Some(document) = self.workflow_editor.document.as_ref() else {
            return;
        };
        if document.text() != loaded.source {
            let why = "The workflow has changed, so nothing was started. Press Run again.";
            self.workflow_editor.refuse(why.to_string());
            return;
        }
        let given = given_inputs(&loaded.workflow, &inputs);
        if let Err(e) = resolve_inputs(&loaded.workflow, given.clone()) {
            self.workflow_editor.question = Some(Question::Start { loaded, inputs });
            self.workflow_editor.error = Some(e.to_string());
            return;
        }
        let file = document.file().clone();
        let starter = self.session.session_id.clone();
        let service = Arc::new(self.workflow_service());
        self.workflow_editor.ended_runs.clear();
        self.start_workflow_work(WorkKind::Start, async move {
            let result = start(&service, file, loaded.source, given, starter.as_deref()).await;
            let viewer = starter.unwrap_or_default();
            Done::Started { viewer, result }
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
            self.workflow_editor.refuse(why.to_string());
            return;
        };
        let task = runtime.spawn(work);
        self.workflow_editor.work = Some(Work { kind, task });
    }

    /// Whether to look up which file a run would use: it is not known for the
    /// focused session's folder, and nothing else runs.
    fn workflow_lookup_due(&self) -> bool {
        let editor = &self.workflow_editor;
        let on_disk = editor.document.as_ref().and_then(Document::saved_text);
        on_disk.is_some()
            && editor.work.is_none()
            && editor
                .lookup
                .as_ref()
                .is_none_or(|lookup| lookup.folder != self.branch_directory())
    }

    /// Whether the housekeeping pass has something to do for the editor.
    pub(super) fn workflow_editor_pending(&self) -> bool {
        self.workflow_editor.work.is_some() || self.workflow_lookup_due()
    }

    /// Adopt what the editor's task did, and look up which file a run would use
    /// when that is not known. Called from the housekeeping pass.
    pub(super) async fn poll_workflow_editor(&mut self) {
        let finished = |work: &mut Work| work.task.is_finished();
        if let Some(work) = self.workflow_editor.work.take_if(finished) {
            match work.task.await {
                Ok(done) => self.adopt_workflow_work(done),
                Err(e) => {
                    tracing::error!(error = %e, "a task of the workflow editor died");
                    let why = "The work stopped unexpectedly. The file may have changed.";
                    self.workflow_editor.refuse(why.to_string());
                }
            }
        }
        if !self.workflow_lookup_due() || tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let Some(document) = self.workflow_editor.document.as_ref() else {
            return;
        };
        let (file, folder) = (document.file().clone(), self.branch_directory());
        let service = Arc::new(self.workflow_service());
        self.start_workflow_work(WorkKind::Lookup, async move {
            let found = blocking(&service, move |service| service.finds_file(&file)).await;
            let result = found.and_then(|found| found).map_err(|e| e.to_string());
            Done::LookedUp(Lookup { folder, result })
        });
    }

    /// Take over what a task did. The document is still the one it was for:
    /// opening another drops a task that reads, and waits for any other.
    fn adopt_workflow_work(&mut self, done: Done) {
        let editor = &mut self.workflow_editor;
        match done {
            Done::LookedUp(lookup) => editor.lookup = Some(lookup),
            Done::Listed(found, unreadable) => {
                editor.found = found;
                editor.unreadable = unreadable;
            }
            Done::Opened(Ok(document)) => editor.document = Some(*document),
            Done::Opened(Err(e)) => {
                editor.error = Some(e.to_string());
                self.list_editable_workflows();
            }
            Done::Saved { text, result } => {
                if let Err(failure) = result {
                    editor.fail(failure);
                    return;
                }
                if let Some(document) = editor.document.as_mut() {
                    document.mark_saved(text);
                }
                // A new file can be found only now.
                editor.lookup = None;
                self.after_workflow_work();
            }
            Done::Loaded {
                folder,
                text,
                result,
            } => {
                // Edited, or another folder focused, while the file was read.
                let is_current = editor.document.as_ref().is_some_and(|d| d.text() == text);
                if !is_current || self.edited_workflow_can_run().is_err() {
                    return;
                }
                let editor = &mut self.workflow_editor;
                match result {
                    Ok(loaded) => {
                        let defaults = loaded.workflow.inputs.iter().filter_map(|(name, input)| {
                            Some((name.clone(), input.default.clone()?))
                        });
                        let inputs = defaults.collect();
                        editor.show();
                        editor.start_folder = folder;
                        editor.question = Some(Question::Start { loaded, inputs });
                    }
                    Err(failure) => editor.fail(failure),
                }
            }
            Done::Started { viewer, result } => {
                let (run_id, result) = match result {
                    Ok(started) => started,
                    Err(failure) => return editor.fail(failure),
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

    /// Do what waited for a save or a start. Asks again when the person has
    /// typed since.
    fn after_workflow_work(&mut self) {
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
    starter: Option<&str>,
) -> Result<(String, ActionResult), Failure> {
    let loaded = load_for_run(service, file, text).await?;
    let handle = service
        .start(&loaded, inputs, starter, PromptMode::Ask)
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
