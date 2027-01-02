//! The workflow that is open in the visual editor.
//!
//! A [`Document`] holds the text of one workflow file and what follows from it:
//! the parsed workflow, its drawing and its problems, together with undo, the
//! selection, the fields that hold something unusable, the dry run and the changes
//! that an agent proposes. It is pure state: the `App` reads and saves the file, a
//! frontend draws the document.
//!
//! Dependencies: `codemason-workflow` (edits to the text, step positions,
//! proposals), `codemason-agent` (the file's identity, the checks before a run, and
//! the limits of a proposal).

use std::collections::BTreeMap;

use codemason_agent::workflow::desk::{DeskError, MAX_STEPS, MAX_TEXT, ProposalState};
use codemason_agent::workflow::{WorkflowFile, WorkflowService, check};
pub use codemason_workflow::{
    CARD, Change, Compare, Edit, EditError, Effect, Field as FormField, FieldType, Input, Issue,
    Item, Limits, MAX_FIELDS, MOST_ITEMS, Mark, Repeat, Role, Severity, Step, With, Workflow,
    asked_for, condition_words, free_id, is_valid_id,
};
use codemason_workflow::{
    COLUMN, Edited, Link, ParseError, Preview, Proposal, ROW, Reference, SpliceError, apply,
    layout, new_text, preview,
};

use crate::workflow_dry_run::DryRunView;
use crate::workflow_pane::Graph;

/// Why nothing can be accepted.
pub(crate) const NOTHING_PROPOSED: &str = "No changes are proposed";

/// The most steps that can be undone.
const UNDO_LIMIT: usize = 200;

/// What the settings panel shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    /// The workflow itself: nothing on the canvas is selected.
    Workflow,
    /// The step with this id.
    Step(String),
    /// This link.
    Link(Link),
}

impl Selection {
    /// Whether `workflow` has what is selected.
    fn exists_in(&self, workflow: &Workflow) -> bool {
        match self {
            Self::Workflow => true,
            Self::Step(id) => workflow.steps.contains_key(id),
            Self::Link(link) => workflow.links.contains(link),
        }
    }

    /// Stay on the same thing when step `from` becomes `to`.
    fn rename_step(&mut self, from: &str, to: &str) {
        let ids = match self {
            Self::Workflow => vec![],
            Self::Step(id) => vec![id],
            Self::Link(link) => vec![&mut link.from, &mut link.to],
        };
        for id in ids.into_iter().filter(|id| *id == from) {
            *id = to.to_string();
        }
    }
}

/// The kinds of step that can be added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    /// An agent with a prompt.
    Agent,
    /// A shell command.
    Command,
    /// A check, at first by an agent.
    Check,
    /// The same for every item of a list, at first by an agent.
    Foreach,
    /// A team of agents from a blueprint, which is chosen afterwards.
    Team,
    /// A goal in a window that the person shares.
    Desktop,
    /// A comparison that chooses the path; what it compares is chosen afterwards.
    Condition,
    /// A form that a person fills in, at first with one text.
    Ask,
    /// A question to a person.
    Approval,
}

/// Whose settings a field belongs to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Owner {
    /// The workflow as a whole.
    Workflow,
    /// The step with this id.
    Step(String),
}

impl Owner {
    /// Whether `workflow` has this owner.
    fn exists_in(&self, workflow: &Workflow) -> bool {
        match self {
            Self::Workflow => true,
            Self::Step(id) => workflow.steps.contains_key(id),
        }
    }
}

/// What stands before the name of a field of a form in the name of its settings.
const OF_FIELD: &str = " of field ";

/// A text field in the settings.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Field {
    /// Whose settings it is in.
    pub owner: Owner,
    /// Its name, as shown to a person and unique for its owner.
    pub name: String,
}

impl Field {
    /// A setting of the field `form_field` in the form of `step`.
    #[must_use]
    pub fn of_form(step: &str, what: &str, form_field: &str) -> Self {
        Self {
            owner: Owner::Step(step.to_string()),
            name: format!("{what}{OF_FIELD}{form_field}"),
        }
    }

    /// The step and the field of a form that it is a setting of. See [`Self::of_form`].
    fn form_field(&self) -> Option<(&str, &str)> {
        let Owner::Step(step) = &self.owner else {
            return None;
        };
        let (_, form_field) = self.name.rsplit_once(OF_FIELD)?;
        Some((step, form_field))
    }

    /// Stay the same field when step `from` becomes `to`.
    fn rename_step(&mut self, from: &str, to: &str) {
        match &mut self.owner {
            Owner::Step(id) if id == from => *id = to.to_string(),
            Owner::Step(_) | Owner::Workflow => {}
        }
    }
}

/// Something with a name that the settings can change. Its name is used only when
/// it is complete ([`Document::finish_name`]): links, templates and steps refer to
/// it, and half a name could be that of something else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Named {
    /// The step with this id.
    Step(String),
    /// The input of this name.
    Input(String),
    /// The role of this name.
    Role(String),
    /// A field in the form of a step.
    Field {
        /// The step.
        step: String,
        /// The field.
        name: String,
    },
}

impl Named {
    /// Its present name.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Step(name) | Self::Input(name) | Self::Role(name) | Self::Field { name, .. } => {
                name
            }
        }
    }

    /// The same thing under another name.
    #[must_use]
    pub fn renamed(&self, to: &str) -> Self {
        let to = to.to_string();
        match self {
            Self::Step(_) => Self::Step(to),
            Self::Input(_) => Self::Input(to),
            Self::Role(_) => Self::Role(to),
            Self::Field { step, .. } => Self::Field {
                step: step.clone(),
                name: to,
            },
        }
    }

    /// The field that its name is typed in.
    #[must_use]
    pub fn field(&self) -> Field {
        let (owner, name) = match self {
            Self::Step(id) => (Owner::Step(id.clone()), "Id".to_string()),
            Self::Input(name) => (Owner::Workflow, format!("Name of input {name}")),
            Self::Role(name) => (Owner::Workflow, format!("Name of role {name}")),
            Self::Field { step, name } => return Field::of_form(step, "Name", name),
        };
        Field { owner, name }
    }

    /// The edit that gives it the name `to`.
    fn rename(&self, to: &str) -> Edit {
        let (from, to) = (self.name().to_string(), to.to_string());
        match self {
            Self::Step(_) => Edit::RenameStep { from, to },
            Self::Input(_) => Edit::RenameInput { from, to },
            Self::Role(_) => Edit::RenameRole { from, to },
            Self::Field { step, .. } => Edit::RenameField {
                step: step.clone(),
                from,
                to,
            },
        }
    }

    /// What `edit` renames, under the old and the new name.
    fn renamed_by(edit: &Edit) -> Option<(Self, Self)> {
        let (named, to) = match edit {
            Edit::RenameStep { from, to } => (Self::Step(from.clone()), to),
            Edit::RenameInput { from, to } => (Self::Input(from.clone()), to),
            Edit::RenameRole { from, to } => (Self::Role(from.clone()), to),
            Edit::RenameField { step, from, to } => {
                let (step, name) = (step.clone(), from.clone());
                (Self::Field { step, name }, to)
            }
            Edit::AddStep { .. }
            | Edit::DeleteStep { .. }
            | Edit::SetStep { .. }
            | Edit::AddLink(_)
            | Edit::DeleteLink(_)
            | Edit::MoveSteps(_)
            | Edit::Arrange
            | Edit::SetName(_)
            | Edit::SetDescription(_)
            | Edit::SetLimits(_)
            | Edit::SetInput { .. }
            | Edit::DeleteInput { .. }
            | Edit::SetRole { .. }
            | Edit::DeleteRole { .. } => return None,
        };
        let to = named.renamed(to);
        Some((named, to))
    }

    /// Whether `workflow` has it.
    fn exists_in(&self, workflow: &Workflow) -> bool {
        match self {
            Self::Step(id) => workflow.steps.contains_key(id),
            Self::Input(name) => workflow.inputs.contains_key(name),
            Self::Role(name) => workflow.roles.contains_key(name),
            Self::Field { step, name } => has_field(workflow, step, name),
        }
    }
}

/// What a field holds that the file cannot store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unfinished {
    /// The text as typed.
    pub text: String,
    /// Why it cannot be stored, for a person.
    pub why: String,
}

/// What closing a document would lose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Contents {
    text: String,
    unfinished: BTreeMap<Field, Unfinished>,
    naming: Option<(Named, String)>,
}

/// A text that undo or redo goes to.
#[derive(Debug)]
struct Past {
    text: String,
    /// What the step between it and the text after it renamed, in order, each under
    /// the old and the new name. Only accepted changes can rename several things.
    renamed: Vec<(Named, Named)>,
}

/// Changes that an agent proposes and the person has not decided about.
#[derive(Debug, Clone)]
pub struct ProposalView {
    /// Which proposal it is. No other one, and no draft, ever gets this number.
    pub number: u64,
    /// The title of the session that it comes from.
    pub from: String,
    /// The changes, with what each one does.
    pub proposal: Proposal,
    /// The workflow with the changes, and what was removed still in it.
    pub preview: Preview,
    /// How [`Self::preview`] is drawn.
    pub graph: Graph,
    /// Whether the person wants the canvas to show it instead of the present workflow.
    /// See [`Self::shows_result`].
    pub is_on_canvas: bool,
    /// Why they could not be accepted, for a person. Until the text changes.
    pub error: Option<String>,
    /// Why [`Self::preview`] is not on the canvas although the person wants it there, for
    /// them: it is the result for an older text, and the changes no longer fit.
    pub outdated: Option<String>,
}

impl ProposalView {
    /// Whether the canvas shows the result now, and not the present workflow.
    #[must_use]
    pub const fn shows_result(&self) -> bool {
        self.is_on_canvas && self.outdated.is_none()
    }
}

/// A proposal, checked against the text that it was made for.
#[derive(Debug)]
pub(crate) struct CheckedProposal {
    pub(crate) view: ProposalView,
    /// The id of the session that it comes from.
    pub(crate) session: String,
    /// The warnings of the result.
    pub(crate) warnings: Vec<Issue>,
}

impl CheckedProposal {
    /// Make `changes` in `text`, which is a workflow, and check the result as a run
    /// would. That takes seconds for a long workflow, so not on the thread of a
    /// frontend.
    ///
    /// # Arguments
    ///
    /// * `file`, `agents`, `issues` - those of the document with this `text`.
    /// * `session`, `from` - see [`Self::session`] and [`ProposalView::from`].
    ///
    /// # Errors
    ///
    /// Why it is not to be shown: a change cannot be made, the result is too large, or
    /// it has an error that `text` does not have.
    pub(crate) fn new(
        file: &WorkflowFile,
        agents: &[String],
        text: &str,
        issues: &[Issue],
        changes: Vec<Change>,
        session: String,
        from: String,
    ) -> Result<Self, DeskError> {
        // Else the first change would be blamed for it.
        let before = Workflow::parse(text).map_err(|e| DeskError::Refused(e.to_string()))?;
        let (proposal, _) = Proposal::new(text, changes)?;
        // Again, for the positions that accepting stores.
        let result = proposal.apply(text, place_of_new_step)?;
        check_size(&before, text, &result)?;
        let found = problems(&result.workflow, file, agents);
        let (errors, warnings): (Vec<Issue>, Vec<Issue>) = found.into_iter().partition(is_error);
        let new = new_errors(errors, issues, || {
            let renamed = only_renamed(before.clone(), text, &proposal);
            problems(&renamed, file, agents)
        });
        if !new.is_empty() {
            return Err(DeskError::Invalid(new));
        }
        let preview = preview(&before, &result.workflow);
        let graph = Graph::new(&preview.workflow);
        Ok(Self {
            view: ProposalView {
                // The app gives it one when it takes the proposal.
                number: 0,
                from,
                proposal,
                preview,
                graph,
                is_on_canvas: false,
                error: None,
                outdated: None,
            },
            session,
            warnings,
        })
    }
}

/// One workflow open in the editor.
#[derive(Debug)]
pub struct Document {
    file: WorkflowFile,
    /// The agent names that a role can use.
    agents: Vec<String>,
    text: String,
    /// What the file holds, or `None` before a new file's first save.
    saved: Option<String>,
    /// What `text` parses to, and what is worked out from that.
    workflow: Workflow,
    graph: Graph,
    issues: Vec<Issue>,
    /// Texts to go back to, the latest last.
    undo: Vec<Past>,
    /// Texts to go forward to, the nearest last.
    redo: Vec<Past>,
    /// The field whose presses still belong to the latest undo step.
    typing: Option<Field>,
    selection: Selection,
    unfinished: BTreeMap<Field, Unfinished>,
    /// The name that is being typed, and for what.
    naming: Option<(Named, String)>,
    /// What was renamed, for [`Self::take_renames`].
    renames: Vec<(Named, Named)>,
    /// The dry run that is open. It walks the present text, which does not change
    /// meanwhile: `App::change_workflow` refuses, and [`Self::replace_text`] ends it.
    dry_run: Option<DryRunView>,
    /// The values typed for dry runs, by input. Each input exists. They are kept
    /// for the next dry run, and are not part of the text.
    dry_run_inputs: BTreeMap<String, String>,
    /// The changes that wait for the person.
    proposal: Option<Box<CheckedProposal>>,
    /// What became of the last changes of each session that wait no more.
    settled: BTreeMap<String, ProposalState>,
}

impl Document {
    /// Open an existing file.
    ///
    /// # Arguments
    ///
    /// * `file` - the file, from `WorkflowService::open_file`.
    /// * `text` - its text, which counts as saved.
    /// * `agents` - the names from `WorkflowService::agent_names`.
    ///
    /// # Errors
    ///
    /// [`ParseError`] when `text` is not a workflow.
    pub fn open(file: WorkflowFile, text: String, agents: Vec<String>) -> Result<Self, ParseError> {
        let workflow = Workflow::parse(&text)?;
        let saved = Some(text.clone());
        Ok(Self::new(file, agents, text, workflow, saved))
    }

    /// Start a workflow without steps, unsaved until its first save.
    ///
    /// # Arguments
    ///
    /// * `file` - the file to create, from `WorkflowService::new_file`.
    /// * `agents` - the names from `WorkflowService::agent_names`.
    #[must_use]
    pub fn create(file: WorkflowFile, agents: Vec<String>) -> Self {
        let text = new_text(&file.name);
        // What `text` parses to, without a parse error that cannot happen.
        let workflow = Workflow {
            version: 1,
            name: file.name.clone(),
            description: String::new(),
            inputs: BTreeMap::new(),
            roles: BTreeMap::new(),
            limits: Limits::default(),
            steps: BTreeMap::new(),
            links: Vec::new(),
            layout: BTreeMap::new(),
        };
        Self::new(file, agents, text, workflow, None)
    }

    /// Start a workflow with what an agent drafted, unsaved until its first save. Its
    /// steps are arranged: a `layout` is left out.
    ///
    /// Checks the workflow, which takes seconds for a long one, so not on the thread
    /// of a frontend.
    ///
    /// # Arguments
    ///
    /// * `file` - the file to create, from `WorkflowService::new_file`.
    /// * `workflow` - what was drafted.
    /// * `agents` - the names from `WorkflowService::agent_names`.
    ///
    /// # Errors
    ///
    /// [`ParseError`] when the file format cannot hold `workflow`.
    pub fn draft(
        file: WorkflowFile,
        workflow: &Workflow,
        agents: Vec<String>,
    ) -> Result<Self, ParseError> {
        let arranged = Workflow {
            layout: BTreeMap::new(),
            ..workflow.clone()
        };
        let text = serde_json::to_string_pretty(&arranged)? + "\n";
        let workflow = Workflow::parse(&text)?;
        Ok(Self::new(file, agents, text, workflow, None))
    }

    fn new(
        file: WorkflowFile,
        agents: Vec<String>,
        text: String,
        workflow: Workflow,
        saved: Option<String>,
    ) -> Self {
        let graph = Graph::new(&workflow);
        let issues = problems(&workflow, &file, &agents);
        Self {
            file,
            agents,
            text,
            saved,
            workflow,
            graph,
            issues,
            undo: Vec::new(),
            redo: Vec::new(),
            typing: None,
            selection: Selection::Workflow,
            unfinished: BTreeMap::new(),
            naming: None,
            renames: Vec::new(),
            dry_run: None,
            dry_run_inputs: BTreeMap::new(),
            proposal: None,
            settled: BTreeMap::new(),
        }
    }

    /// The file this is, or will be, saved to.
    #[must_use]
    pub const fn file(&self) -> &WorkflowFile {
        &self.file
    }

    /// The text as it would be saved.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// What the text holds.
    #[must_use]
    pub const fn workflow(&self) -> &Workflow {
        &self.workflow
    }

    /// How the workflow is drawn.
    #[must_use]
    pub const fn graph(&self) -> &Graph {
        &self.graph
    }

    /// The names that a role can use as its agent.
    #[must_use]
    pub fn agents(&self) -> &[String] {
        &self.agents
    }

    /// Everything that is wrong with the workflow, as a run would find it.
    #[must_use]
    pub fn issues(&self) -> &[Issue] {
        &self.issues
    }

    /// What is selected; it always exists.
    #[must_use]
    pub const fn selection(&self) -> &Selection {
        &self.selection
    }

    /// Select something, or the workflow when it does not exist.
    ///
    /// Selecting something else ends typing, so that coming back to a field
    /// starts a new undo step.
    pub fn select(&mut self, selection: Selection) {
        if selection != self.selection {
            self.end_typing();
            self.selection = selection;
            self.drop_missing();
        }
    }

    /// Make an edit, as one undo step.
    ///
    /// An edit that leaves the text as it is adds no undo step.
    ///
    /// # Arguments
    ///
    /// * `edit` - the edit.
    /// * `field` - the text field typed in, or `None`. Edits from one field
    ///   that follow each other are one undo step.
    ///
    /// # Errors
    ///
    /// [`EditError`] when the edit is refused; nothing has changed then. Show
    /// it with [`Self::explain`].
    pub fn edit(&mut self, edit: &Edit, field: Option<&Field>) -> Result<(), EditError> {
        let Edited { text, workflow } = apply(&self.text, edit)?;
        let same_field = field.is_some() && self.typing.as_ref() == field;
        if !same_field {
            self.end_typing();
        }
        if text == self.text {
            return Ok(());
        }
        let renamed = Named::renamed_by(edit);
        if !same_field {
            self.push_undo(Vec::new());
        }
        if let (Some((from, to)), Some(step)) = (&renamed, self.undo.last_mut()) {
            // Typing on in one field renames the same thing again.
            let first = step.renamed.pop().map_or_else(|| from.clone(), |it| it.0);
            step.renamed = vec![(first, to.clone())];
        }
        self.redo.clear();
        self.typing = field.cloned();
        // Typed back to where it began: undoing that would do nothing visible.
        if self.undo.last().is_some_and(|past| past.text == text) {
            self.undo.pop();
            self.end_typing();
        }

        if let Some((from, to)) = renamed {
            self.follow(from, to);
        }
        if let Edit::RenameStep { from, to } = edit {
            if let Some(field) = &mut self.typing {
                field.rename_step(from, to);
            }
            let unfinished = std::mem::take(&mut self.unfinished).into_iter();
            self.unfinished = unfinished
                .map(|(mut field, what)| {
                    field.rename_step(from, to);
                    (field, what)
                })
                .collect();
        }
        if let Edit::RenameField { step, from, to } = edit {
            // Its name is used now. What else is unfinished there goes with it.
            let name = Field::of_form(step, "Name", from);
            self.unfinished.remove(&name);
            let unfinished = std::mem::take(&mut self.unfinished).into_iter();
            self.unfinished = unfinished
                .map(|(mut field, what)| {
                    if field.form_field() == Some((step, from)) {
                        let kept = field.name.len() - from.len();
                        field.name.replace_range(kept.., to);
                    }
                    (field, what)
                })
                .collect();
        }
        // Their name fields are gone, or are other fields now.
        match edit {
            Edit::RenameInput { from: name, .. } | Edit::DeleteInput { name } => {
                self.unfinished.remove(&Named::Input(name.clone()).field());
            }
            Edit::RenameRole { from: name, .. } | Edit::DeleteRole { name } => {
                self.unfinished.remove(&Named::Role(name.clone()).field());
            }
            Edit::AddStep { .. }
            | Edit::DeleteStep { .. }
            | Edit::RenameStep { .. }
            | Edit::SetStep { .. }
            | Edit::AddLink(_)
            | Edit::DeleteLink(_)
            | Edit::MoveSteps(_)
            | Edit::Arrange
            | Edit::SetName(_)
            | Edit::SetDescription(_)
            | Edit::SetLimits(_)
            | Edit::SetInput { .. }
            | Edit::RenameField { .. }
            | Edit::SetRole { .. } => {}
        }
        self.show(text, workflow);
        Ok(())
    }

    /// Record what was typed as the name of `named`, without using it yet.
    ///
    /// Until [`Self::finish_name`] it counts as unsaved.
    ///
    /// # Arguments
    ///
    /// * `named` - what gets the name.
    /// * `text` - the text in its field. Its present name ends the typing.
    pub fn type_name(&mut self, named: Named, text: String) {
        self.end_typing();
        self.set_unfinished(&named.field(), None);
        let is_other = named.name() != text && named.exists_in(&self.workflow);
        self.naming = is_other.then_some((named, text));
    }

    /// The name that is being typed, and for what.
    #[must_use]
    pub fn typed_name(&self) -> Option<(&Named, &str)> {
        let (named, text) = self.naming.as_ref()?;
        Some((named, text))
    }

    /// Use the name that is being typed, if there is one, as one undo step. One
    /// that cannot be used stays in its field, which is unfinished then.
    ///
    /// # Returns
    ///
    /// What was renamed, under its new name.
    ///
    /// # Errors
    ///
    /// [`EditError`] when the reason is not the name. The old one is back then.
    pub fn finish_name(&mut self) -> Result<Option<Named>, EditError> {
        let Some((named, text)) = self.naming.take() else {
            return Ok(None);
        };
        match self.edit(&named.rename(&text), None) {
            Ok(()) => Ok(Some(named.renamed(&text))),
            Err(e @ (EditError::InvalidId(_) | EditError::Taken(_))) => {
                let why = if text.is_empty() {
                    "it cannot be empty".to_string()
                } else {
                    e.to_string()
                };
                self.set_unfinished(&named.field(), Some(Unfinished { text, why }));
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    /// What was renamed since the last call, in order, each under its old and its
    /// new name. For whoever keeps something by name, such as which control has
    /// the keyboard: a save, undo and redo rename too.
    pub fn take_renames(&mut self) -> Vec<(Named, Named)> {
        std::mem::take(&mut self.renames)
    }

    /// Stay on `from`, which is `to` now.
    fn follow(&mut self, from: Named, to: Named) {
        if let (Named::Step(from), Named::Step(to)) = (&from, &to) {
            self.selection.rename_step(from, to);
        }
        if let (Named::Input(from), Named::Input(to)) = (&from, &to)
            && let Some(value) = self.dry_run_inputs.remove(from)
        {
            self.dry_run_inputs.insert(to.clone(), value);
        }
        self.renames.push((from, to));
    }

    /// A sentence for a person about an edit that this document refused.
    #[must_use]
    pub fn explain(&self, error: &EditError) -> String {
        match error {
            // Only `layout` can be read with a repeated key.
            EditError::Splice(SpliceError::Duplicate(id))
                if self.workflow.layout.contains_key(id) =>
            {
                format!("The file lists the position of `{id}` twice. `Arrange` repairs it.")
            }
            EditError::Splice(_)
            | EditError::Parse(_)
            | EditError::Unknown(_)
            | EditError::Taken(_)
            | EditError::InvalidId(_)
            | EditError::DuplicateLink
            | EditError::NotFinite(_)
            | EditError::Mismatch => error.to_string(),
        }
    }

    /// Make the next edit a new undo step, whatever field it comes from.
    pub fn end_typing(&mut self) {
        self.typing = None;
    }

    /// Whether there is a step to go back.
    #[must_use]
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() || self.naming.is_some() || self.refused_name().is_some()
    }

    /// Whether there is an undone step to go forward. Not while a name is typed
    /// or was refused: that is a new change, which redo would drop.
    #[must_use]
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty() && self.naming.is_none() && self.refused_name().is_none()
    }

    /// The field that still has a name that cannot be used. Of several, one that
    /// the settings show now.
    fn refused_name(&self) -> Option<&Field> {
        let shown = match &self.selection {
            Selection::Workflow => Some(Owner::Workflow),
            Selection::Step(id) => Some(Owner::Step(id.clone())),
            Selection::Link(_) => None,
        };
        let mut refused = self.unfinished.keys().filter(|field| self.is_name(field));
        let first = refused.clone().next();
        refused
            .find(|field| Some(&field.owner) == shown.as_ref())
            .or(first)
    }

    /// Whether `field` is one that a name is typed in.
    fn is_name(&self, field: &Field) -> bool {
        let Workflow { inputs, roles, .. } = &self.workflow;
        match &field.owner {
            Owner::Step(id) => {
                let is_form_name = |(step, name)| *field == Field::of_form(step, "Name", name);
                *field == Named::Step(id.clone()).field()
                    || field.form_field().is_some_and(is_form_name)
            }
            Owner::Workflow => {
                let mut inputs = inputs.keys().map(|name| Named::Input(name.clone()));
                let mut roles = roles.keys().map(|name| Named::Role(name.clone()));
                inputs.any(|it| it.field() == *field) || roles.any(|it| it.field() == *field)
            }
        }
    }

    /// Go back one step; false when there is none. A name that is being typed, or
    /// was refused and is still in its field, is a step of its own.
    ///
    /// Going back in the text drops unfinished fields, which belonged to the text
    /// before.
    pub fn undo(&mut self) -> bool {
        self.end_typing();
        if self.naming.take().is_some() {
            return true;
        }
        if let Some(field) = self.refused_name().cloned() {
            self.unfinished.remove(&field);
            return true;
        }
        let Some((text, workflow)) = latest(&self.undo) else {
            return false;
        };
        let renamed = self.undo.pop().map(|past| past.renamed);
        let renamed = renamed.unwrap_or_default();
        self.redo.push(Past {
            text: self.text.clone(),
            renamed: renamed.clone(),
        });
        for (from, to) in renamed.into_iter().rev() {
            self.follow(to, from);
        }
        self.restore(text, workflow);
        true
    }

    /// Go forward one step that was undone; false when [`Self::can_redo`] is.
    ///
    /// Drops unfinished fields, which belonged to the text before.
    pub fn redo(&mut self) -> bool {
        if !self.can_redo() {
            return false;
        }
        self.end_typing();
        let Some((text, workflow)) = latest(&self.redo) else {
            return false;
        };
        let renamed = self.redo.pop().map(|past| past.renamed);
        let renamed = renamed.unwrap_or_default();
        self.push_undo(renamed.clone());
        for (from, to) in renamed {
            self.follow(from, to);
        }
        self.restore(text, workflow);
        true
    }

    /// The text that the file was last known to hold, or `None` for a new
    /// workflow that was never saved.
    #[must_use]
    pub fn saved_text(&self) -> Option<&str> {
        self.saved.as_deref()
    }

    /// Whether closing would lose something: the text differs from the saved
    /// text, a field is unfinished, or a name is being typed.
    #[must_use]
    pub fn is_unsaved(&self) -> bool {
        self.saved.as_ref() != Some(&self.text)
            || !self.unfinished.is_empty()
            || self.naming.is_some()
    }

    /// What closing would lose, to tell later whether more was typed.
    pub(crate) fn contents(&self) -> Contents {
        Contents {
            text: self.text.clone(),
            unfinished: self.unfinished.clone(),
            naming: self.naming.clone(),
        }
    }

    /// Record that the file holds `text`.
    ///
    /// That can be an older text than the present one, because a person can
    /// type during a save. Ends typing, so that undo can stop at a saved text.
    pub fn mark_saved(&mut self, text: String) {
        self.end_typing();
        self.saved = Some(text);
    }

    /// Replace the whole text, as one undo step.
    ///
    /// Drops unfinished fields, and ends the dry run, which was one of the text
    /// before. The text counts as unsaved until [`Self::mark_saved`] says that the
    /// file holds it.
    ///
    /// # Errors
    ///
    /// [`ParseError`] when `text` is not a workflow; nothing has changed then.
    pub fn replace_text(&mut self, text: String) -> Result<(), ParseError> {
        let workflow = Workflow::parse(&text)?;
        self.end_typing();
        self.unfinished.clear();
        self.naming = None;
        self.dry_run = None;
        if text != self.text {
            self.push_undo(Vec::new());
            self.redo.clear();
            self.show(text, workflow);
        }
        Ok(())
    }

    /// The changes that an agent proposes and the person has not decided about.
    #[must_use]
    pub fn proposal(&self) -> Option<&ProposalView> {
        self.proposal.as_ref().map(|it| &it.view)
    }

    /// What the agent of `session` is to know of proposals: that one waits, its own or
    /// not, or else what became of its last one. Of another session's it hears only that
    /// one ended, not what the person decided.
    pub(crate) fn proposal_state_for(&self, session: &str) -> Option<ProposalState> {
        match &self.proposal {
            Some(own) if own.session == session => Some(ProposalState::Waiting),
            Some(_) => Some(ProposalState::OtherSessionWaits),
            None => self.settled.get(session).copied().or_else(|| {
                let mut others = self.settled.values();
                let has_ended = others.any(|state| *state == ProposalState::Ended);
                has_ended.then_some(ProposalState::OtherSessionEnded)
            }),
        }
    }

    /// Have `proposal`, which was made for the present text, wait for the person,
    /// instead of one that waits.
    pub(crate) fn propose(&mut self, proposal: Box<CheckedProposal>) {
        self.proposal = Some(proposal);
    }

    /// Let go of the changes that wait. The text stays. `state` is what became of them.
    pub(crate) fn settle_proposal(&mut self, state: ProposalState) {
        if let Some(proposal) = self.proposal.take() {
            self.settled.insert(proposal.session, state);
        }
    }

    /// Have the canvas show the result of the changes that wait, or the present
    /// workflow. The result has what was edited since the changes came. If they no longer
    /// fit there is none, and [`ProposalView::outdated`] says so.
    pub(crate) fn show_proposal_on_canvas(&mut self, on: bool) {
        let Some(CheckedProposal { view, .. }) = self.proposal.as_deref_mut() else {
            return;
        };
        view.is_on_canvas = on;
        view.outdated = None;
        if !on {
            return;
        }
        match view.proposal.apply(&self.text, place_of_new_step) {
            Ok(result) => {
                view.preview = preview(&self.workflow, &result.workflow);
                view.graph = Graph::new(&view.preview.workflow);
            }
            Err(misfit) => {
                view.outdated = Some(format!(
                    "The canvas shows the present workflow: {misfit}. Undo your edit, or refuse \
                     the changes."
                ));
            }
        }
    }

    /// Make the changes that wait, all of them, as one undo step. A name that is being
    /// typed is used first, as a step of its own.
    ///
    /// The result is checked once, as after any edit, and the text as well when the
    /// result seems to have a new error.
    ///
    /// # Errors
    ///
    /// Why not, for a person, which [`ProposalView::error`] says from then on. Nothing
    /// else has changed then: the name is still being typed, too.
    pub(crate) fn accept_proposal(&mut self) -> Result<(), String> {
        let accepted = self.make_proposed_changes();
        match &accepted {
            Ok(()) => self.settle_proposal(ProposalState::Accepted),
            Err(why) => {
                if let Some(proposal) = &mut self.proposal {
                    proposal.view.error = Some(why.clone());
                }
            }
        }
        accepted
    }

    fn make_proposed_changes(&mut self) -> Result<(), String> {
        let Some(CheckedProposal { view, .. }) = self.proposal.as_deref() else {
            return Err(NOTHING_PROPOSED.to_string());
        };
        let proposal = view.proposal.clone();
        // On copies, until nothing can go wrong any more.
        let named = self.naming.as_ref();
        let named = named.map(|(named, to)| apply(&self.text, &named.rename(to)));
        let named = named.transpose().map_err(|e| {
            let why = self.explain(&e);
            format!("Nothing was changed. The name that is being typed cannot be used: {why}")
        })?;
        let (text, workflow, known) = match &named {
            Some(named) => (&named.text, &named.workflow, &[][..]),
            None => (&self.text, &self.workflow, &self.issues[..]),
        };
        let result = proposal.apply(text, place_of_new_step).map_err(|misfit| {
            format!("Nothing was changed: {misfit}. Undo your edit, or refuse the changes.")
        })?;
        check_size(workflow, text, &result).map_err(|e| {
            let kib = MAX_TEXT / 1024;
            if matches!(e, DeskError::AlreadyTooLarge) {
                format!(
                    "Nothing was changed: the workflow already has more than {MAX_STEPS} steps or \
                     {kib} KiB of text, and would get larger."
                )
            } else {
                format!(
                    "Nothing was changed: the workflow would have more than {MAX_STEPS} steps or \
                     {kib} KiB of text."
                )
            }
        })?;
        let issues = problems(&result.workflow, &self.file, &self.agents);
        let errors = issues.iter().filter(|it| is_error(it)).cloned().collect();
        let new = new_errors(errors, known, || {
            let renamed = only_renamed(workflow.clone(), text, &proposal);
            problems(&renamed, &self.file, &self.agents)
        });
        if let Some(Issue { step, message, .. }) = new.first() {
            let place = step.as_ref().map(|id| format!("step `{id}`: "));
            let place = place.unwrap_or_default();
            return Err(format!(
                "Nothing was changed, because there would be a new error: {place}{message}"
            ));
        }

        self.finish_name().map_err(|e| self.explain(&e))?;
        self.end_typing();
        self.redo.clear();
        let mut renamed = Vec::new();
        for item in proposal.items() {
            renamed.extend(self.follow_change(&item.change));
        }
        self.push_undo(renamed);
        self.show_checked(result.text, result.workflow, issues);
        Ok(())
    }

    /// Let the selection, and what is kept by name, stay on what it is about when
    /// `change` is made. Another thing can get the name of a deleted one later in the
    /// same list.
    ///
    /// # Returns
    ///
    /// What it renames, under the old and the new name.
    fn follow_change(&mut self, change: &Change) -> Option<(Named, Named)> {
        let renamed = match change {
            Change::RenameStep { from, to } => (Named::Step(from.clone()), to),
            Change::RenameInput { from, to } => (Named::Input(from.clone()), to),
            Change::RenameRole { from, to } => (Named::Role(from.clone()), to),
            Change::DeleteStep { id } => {
                let is_gone = match &self.selection {
                    Selection::Workflow => false,
                    Selection::Step(selected) => selected == id,
                    Selection::Link(link) => link.from == *id || link.to == *id,
                };
                if is_gone {
                    self.selection = Selection::Workflow;
                }
                return None;
            }
            Change::DeleteInput { name } => {
                self.dry_run_inputs.remove(name);
                return None;
            }
            Change::AddStep { .. }
            | Change::SetStep { .. }
            | Change::AddLink { .. }
            | Change::DeleteLink { .. }
            | Change::SetDescription { .. }
            | Change::SetLimits { .. }
            | Change::SetInput { .. }
            | Change::SetRole { .. }
            | Change::DeleteRole { .. } => return None,
        };
        let (from, to) = (renamed.0.clone(), renamed.0.renamed(renamed.1));
        self.follow(from.clone(), to.clone());
        Some((from, to))
    }

    /// Add a step with a free id, and select it.
    ///
    /// An agent or a check gets the first role, or a new role `worker`. The
    /// step gets a stored position only when the file stores positions.
    ///
    /// # Errors
    ///
    /// As [`Self::edit`].
    pub fn add_step(&mut self, kind: StepKind) -> Result<(), EditError> {
        let mut new_role = None;
        let mut role = || {
            self.workflow
                .roles
                .keys()
                .next()
                .cloned()
                .unwrap_or_else(|| {
                    let name = "worker".to_string();
                    let agent = "general".to_string();
                    new_role = Some((name.clone(), Role { agent, model: None }));
                    name
                })
        };
        let step = match kind {
            StepKind::Agent => Step::Agent {
                role: role(),
                prompt: String::new(),
                timeout_secs: None,
            },
            StepKind::Command => Step::Command {
                run: String::new(),
                timeout_secs: None,
            },
            StepKind::Check => Step::Check {
                role: Some(role()),
                prompt: Some(String::new()),
                run: None,
                repeat: None,
                timeout_secs: None,
            },
            // Without a list the problems say what to do.
            StepKind::Foreach => Step::Foreach {
                items: String::new(),
                max_items: 20,
                parallel: None,
                role: Some(role()),
                prompt: Some(String::new()),
                run: None,
                timeout_secs: None,
            },
            // Empty until a blueprint and its context are chosen.
            StepKind::Team => Step::Team {
                blueprint: String::new(),
                context: String::new(),
                model: None,
                timeout_secs: None,
            },
            // Empty until the goal and the window are typed.
            StepKind::Desktop => Step::Desktop {
                goal: String::new(),
                app: String::new(),
                timeout_secs: 300,
            },
            // Without a value the problems say what to do.
            StepKind::Condition => Step::Condition {
                value: String::new(),
                field: None,
                compare: Compare::Is,
                with: With::Text(String::new()),
            },
            // Without a message the problems say what to do.
            StepKind::Ask => Step::Ask {
                message: String::new(),
                fields: vec![text_field("answer".to_string(), true)],
            },
            StepKind::Approval => Step::Approval {
                message: String::new(),
            },
        };
        let id = self.new_id(step.kind());
        let add = Edit::AddStep {
            id: id.clone(),
            step,
            role: new_role,
            at: (!self.workflow.layout.is_empty()).then(|| free_place(&self.graph.positions)),
        };
        self.edit(&add, None)?;
        self.select(Selection::Step(id));
        Ok(())
    }

    /// Move a step's card, to whole points.
    ///
    /// Also stores the position of every step that has none, so that no other
    /// card jumps when the steps are arranged again.
    ///
    /// # Errors
    ///
    /// As [`Self::edit`].
    pub fn move_step(&mut self, id: &str, to: [f64; 2]) -> Result<(), EditError> {
        let positions = self.positions_with(id, to);
        self.edit(&Edit::MoveSteps(positions), None)
    }

    /// Move a step's card by a key, from where it is drawn.
    ///
    /// Everything that one held key does is one undo step.
    ///
    /// # Arguments
    ///
    /// * `id` - the step. Without such a step nothing happens.
    /// * `by` - how far to move it, in points.
    /// * `is_repeat` - whether the key was already held, so that this goes on
    ///   with the move before it.
    ///
    /// # Errors
    ///
    /// As [`Self::edit`].
    pub fn nudge_step(&mut self, id: &str, by: [f64; 2], is_repeat: bool) -> Result<(), EditError> {
        let Some([x, y]) = self.graph.positions.get(id).copied() else {
            return Ok(());
        };
        if !is_repeat {
            self.end_typing();
        }
        // A held key goes on like the typing in one field.
        let held = Field {
            owner: Owner::Step(id.to_string()),
            name: "position".to_string(),
        };
        let positions = self.positions_with(id, [x + by[0], y + by[1]]);
        self.edit(&Edit::MoveSteps(positions), Some(&held))
    }

    /// Every position to store when the step `id` moves to `to`.
    fn positions_with(&self, id: &str, to: [f64; 2]) -> BTreeMap<String, [f64; 2]> {
        // A stored position that is not drawn is unusable, so it counts as none.
        let mut positions = self.graph.positions.clone();
        positions.retain(|id, at| self.workflow.layout.get(id) != Some(at));
        positions.insert(id.to_string(), to);
        positions
    }

    /// Record that a field holds something that cannot be stored, or no longer.
    ///
    /// Such a field blocks saving and running, so that what it holds is not
    /// dropped unseen. It follows its step when that is renamed, and is dropped
    /// when that is deleted. A field of a step that does not exist is ignored.
    ///
    /// # Arguments
    ///
    /// * `field` - the field, whatever is selected.
    /// * `unfinished` - what it holds, or `None` when it is fine.
    pub fn set_unfinished(&mut self, field: &Field, unfinished: Option<Unfinished>) {
        match unfinished {
            Some(what) if field.owner.exists_in(&self.workflow) => {
                self.unfinished.insert(field.clone(), what);
            }
            Some(_) | None => {
                self.unfinished.remove(field);
            }
        }
    }

    /// What `field` holds that cannot be stored, to show it again.
    #[must_use]
    pub fn unfinished_in(&self, field: &Field) -> Option<&Unfinished> {
        self.unfinished.get(field)
    }

    /// A field that cannot be stored yet, and what it holds. Nothing may be
    /// saved while there is one.
    #[must_use]
    pub fn unfinished(&self) -> Option<(&Field, &Unfinished)> {
        self.unfinished.first_key_value()
    }

    /// What a person typed that [`Self::text`] does not have: each field, and
    /// what it holds.
    #[must_use]
    pub fn left_out(&self) -> Vec<String> {
        let typed = self.naming.as_ref();
        let typed = typed.map(|(named, text)| (named.field(), text));
        let unfinished = self.unfinished.iter();
        let unfinished = unfinished.map(|(field, it)| (field.clone(), &it.text));
        typed
            .into_iter()
            .chain(unfinished)
            .map(|(Field { owner, name }, text)| match owner {
                Owner::Workflow => format!("`{name}`: {text}"),
                Owner::Step(id) => format!("Step `{id}`, `{name}`: {text}"),
            })
            .collect()
    }

    /// Whether the document can be saved. One with errors can.
    ///
    /// # Errors
    ///
    /// Why not, for a person: a field is unfinished.
    pub fn can_save(&self) -> Result<(), String> {
        if let Some((Field { owner, name }, Unfinished { why, .. })) = self.unfinished() {
            return Err(match owner {
                Owner::Workflow => format!("Finish `{name}` first: {why}"),
                Owner::Step(id) => format!("Step `{id}`: finish `{name}` first: {why}"),
            });
        }
        Ok(())
    }

    /// Whether the document is ready to run.
    ///
    /// # Errors
    ///
    /// Why not, for a person: an unfinished field, an error or unsaved changes.
    pub fn can_run(&self) -> Result<(), String> {
        self.can_dry_run()?;
        if self.is_unsaved() {
            return Err("Save the changes first".to_string());
        }
        Ok(())
    }

    /// Whether the workflow can have a dry run, which needs no saved text.
    ///
    /// # Errors
    ///
    /// Why not, for a person: an unfinished field or an error.
    pub fn can_dry_run(&self) -> Result<(), String> {
        self.can_save()?;
        let mut issues = self.issues.iter();
        if let Some(issue) = issues.find(|issue| issue.severity == Severity::Error) {
            let what = issue.step.as_ref().map(|step| format!("`{step}`"));
            let what = what.as_deref().unwrap_or("this");
            return Err(format!("Fix {what} first: {}", issue.message));
        }
        Ok(())
    }

    /// The dry run that is open, if any.
    #[must_use]
    pub const fn dry_run(&self) -> Option<&DryRunView> {
        self.dry_run.as_ref()
    }

    /// The dry run that is open, to choose or select in it.
    pub(crate) const fn dry_run_mut(&mut self) -> Option<&mut DryRunView> {
        self.dry_run.as_mut()
    }

    /// Start a dry run of the present text, instead of one that is open.
    ///
    /// # Errors
    ///
    /// As [`Self::can_dry_run`]; nothing has changed then.
    pub(crate) fn start_dry_run(&mut self) -> Result<(), String> {
        self.can_dry_run()?;
        self.dry_run = Some(DryRunView::new(self.workflow.clone()));
        Ok(())
    }

    /// End the dry run. The values typed for it are kept.
    pub(crate) fn close_dry_run(&mut self) {
        self.dry_run = None;
    }

    /// The inputs of a dry run, by name: what was typed, or else the default. An
    /// input with neither is left out.
    #[must_use]
    pub fn dry_run_inputs(&self) -> BTreeMap<String, String> {
        let inputs = self.workflow.inputs.iter();
        inputs
            .filter_map(|(name, input)| {
                let value = self.dry_run_inputs.get(name).or(input.default.as_ref())?;
                Some((name.clone(), value.clone()))
            })
            .collect()
    }

    /// Keep what was typed for an input in a dry run.
    ///
    /// # Arguments
    ///
    /// * `name` - the input. One that the workflow does not have is ignored.
    /// * `value` - the whole text of its field, also when that is empty.
    pub(crate) fn set_dry_run_input(&mut self, name: &str, value: String) {
        if self.workflow.inputs.contains_key(name) {
            self.dry_run_inputs.insert(name.to_string(), value);
        }
    }

    /// Make the present text the one that undo goes back to. `renamed` is what
    /// the step from it renames.
    fn push_undo(&mut self, renamed: Vec<(Named, Named)>) {
        if self.undo.len() == UNDO_LIMIT {
            self.undo.remove(0);
        }
        let text = self.text.clone();
        self.undo.push(Past { text, renamed });
    }

    /// Show a text from undo or redo.
    fn restore(&mut self, text: String, workflow: Workflow) {
        self.unfinished.clear();
        self.naming = None;
        self.show(text, workflow);
    }

    /// Make `text`, which holds `workflow`, the present text.
    fn show(&mut self, text: String, workflow: Workflow) {
        let issues = problems(&workflow, &self.file, &self.agents);
        self.show_checked(text, workflow, issues);
    }

    /// [`Self::show`] for a `workflow` that has these `issues`.
    fn show_checked(&mut self, text: String, workflow: Workflow, issues: Vec<Issue>) {
        let before = std::mem::replace(&mut self.workflow, workflow);
        let now = &self.workflow;
        if before.steps != now.steps || before.links != now.links || before.layout != now.layout {
            self.graph = Graph::new(now);
        }
        self.issues = issues;
        self.text = text;
        if let Some(proposal) = &mut self.proposal {
            // That was about the text of before.
            proposal.view.error = None;
        }
        self.drop_missing();
    }

    /// Let go of what the workflow no longer has.
    fn drop_missing(&mut self) {
        if !self.selection.exists_in(&self.workflow) {
            self.selection = Selection::Workflow;
        }
        self.unfinished.retain(|field, _| {
            let is_there = |(step, name)| has_field(&self.workflow, step, name);
            field.owner.exists_in(&self.workflow) && field.form_field().is_none_or(is_there)
        });
        let naming = self.naming.take();
        self.naming = naming.filter(|(named, _)| named.exists_in(&self.workflow));
        self.dry_run_inputs
            .retain(|name, _| self.workflow.inputs.contains_key(name));
    }

    /// A new field for the form of step `id`: an optional text. Its name is free, and
    /// nothing left from a deleted field names it, which would silently read the new one.
    #[must_use]
    pub fn new_form_field(&self, id: &str) -> FormField {
        let mut used: Vec<String> = match self.workflow.steps.get(id) {
            Some(Step::Ask { fields, .. }) => fields.iter().map(|it| it.name.clone()).collect(),
            Some(_) | None => Vec::new(),
        };
        if let Some((Named::Field { .. }, typed)) = &self.naming {
            used.push(typed.clone());
        }
        loop {
            let name = free_id("field", used.iter().map(String::as_str));
            let is_read = |step: &Step| matches!(step, Step::Condition { field: Some(field), .. } if *field == name);
            if !mentions(&self.workflow, &answer_placeholder(id, &name))
                && !self.workflow.steps.values().any(is_read)
            {
                return text_field(name, false);
            }
            used.push(name);
        }
    }

    /// A free id for a new step, that nothing left from a deleted step names:
    /// a `repeat` or a template would silently take the new step for it.
    fn new_id(&self, kind: &str) -> String {
        let mut used: Vec<String> = self.workflow.steps.keys().cloned().collect();
        // Nor one that is being typed, which would be refused as taken then.
        if let Some((Named::Step(_), typed)) = &self.naming {
            used.push(typed.clone());
        }
        loop {
            let id = free_id(kind, used.iter().map(String::as_str));
            if !is_named(&self.workflow, &id) {
                return id;
            }
            used.push(id);
        }
    }
}

/// Whether the form of `step` has the field `name`.
fn has_field(workflow: &Workflow, step: &str, name: &str) -> bool {
    matches!(workflow.steps.get(step), Some(Step::Ask { fields, .. })
        if fields.iter().any(|field| field.name == name))
}

/// A field of a form that takes a text.
fn text_field(name: String, required: bool) -> FormField {
    FormField {
        name,
        label: None,
        kind: FieldType::Text,
        help: None,
        required,
        default: None,
        options: Vec::new(),
    }
}

/// A place in the leftmost column that is clear of every card in `positions`.
fn free_place(positions: &BTreeMap<String, [f64; 2]>) -> [f64; 2] {
    let cards = || positions.values();
    // Whole points, because that is what is stored.
    let least = |axis: usize| cards().map(|at| at[axis].floor()).reduce(f64::min);
    let (x, mut y) = (least(0).unwrap_or(0.0), least(1).unwrap_or(0.0));
    while cards().any(|at| (at[0] - x).abs() < COLUMN && (at[1] - y).abs() < ROW) {
        y += ROW;
    }
    [x, y]
}

/// The position to store for a step that is added to `workflow`, as
/// [`Document::add_step`] does it.
fn place_of_new_step(workflow: &Workflow) -> Option<[f64; 2]> {
    (!workflow.layout.is_empty()).then(|| free_place(&layout(workflow)))
}

/// Check the `result` of a proposal for `workflow`, whose text is `text`, against the
/// limits. A person can have made a larger workflow, which changes may make smaller.
///
/// # Errors
///
/// [`DeskError::TooLarge`] when the result is over a limit and larger in that measure than
/// it was, or [`DeskError::AlreadyTooLarge`] when it was over that limit before.
fn check_size(workflow: &Workflow, text: &str, result: &Edited) -> Result<(), DeskError> {
    let steps = (workflow.steps.len(), result.workflow.steps.len(), MAX_STEPS);
    let bytes = (text.len(), result.text.len(), MAX_TEXT);
    for (before, after, limit) in [steps, bytes] {
        if after > limit && after > before {
            return Err(if before > limit {
                DeskError::AlreadyTooLarge
            } else {
                DeskError::TooLarge
            });
        }
    }
    Ok(())
}

/// Whether `issue` stops a run.
fn is_error(issue: &Issue) -> bool {
    issue.severity == Severity::Error
}

/// The errors that the changes of a proposal bring.
///
/// # Arguments
///
/// * `errors` - all those of the result.
/// * `known` - issues of the text before.
/// * `renamed` - the issues of the text before with only the renames made
///   ([`only_renamed`]), because an old error can name something that is renamed. That
///   is another whole check, so it is only asked for when `known` does not do.
fn new_errors(
    mut errors: Vec<Issue>,
    known: &[Issue],
    renamed: impl FnOnce() -> Vec<Issue>,
) -> Vec<Issue> {
    errors.retain(|error| !known.contains(error));
    if !errors.is_empty() {
        let old = renamed();
        errors.retain(|error| !old.contains(error));
    }
    errors
}

/// `workflow`, which `text` holds, with only the renames of `proposal`: its problems
/// are the old ones under the new names.
///
/// A rename that cannot be made alone is left out, such as one to the name of a step
/// that the list deletes first. An old error there counts as new, and the agent is
/// told about it.
fn only_renamed(mut workflow: Workflow, text: &str, proposal: &Proposal) -> Workflow {
    let mut text = text.to_string();
    for item in proposal.items() {
        let edit = match item.change.clone() {
            Change::RenameStep { from, to } => Edit::RenameStep { from, to },
            Change::RenameInput { from, to } => Edit::RenameInput { from, to },
            Change::RenameRole { from, to } => Edit::RenameRole { from, to },
            Change::AddStep { .. }
            | Change::DeleteStep { .. }
            | Change::SetStep { .. }
            | Change::AddLink { .. }
            | Change::DeleteLink { .. }
            | Change::SetDescription { .. }
            | Change::SetLimits { .. }
            | Change::SetInput { .. }
            | Change::DeleteInput { .. }
            | Change::SetRole { .. }
            | Change::DeleteRole { .. } => continue,
        };
        if let Ok(renamed) = apply(&text, &edit) {
            (text, workflow) = (renamed.text, renamed.workflow);
        }
    }
    workflow
}

/// The last of `texts` and what it holds. Each was shown before, so it parses.
fn latest(texts: &[Past]) -> Option<(String, Workflow)> {
    let text = &texts.last()?.text;
    let Ok(workflow) = Workflow::parse(text) else {
        return None;
    };
    Some((text.clone(), workflow))
}

/// The checks before a run, without I/O.
fn problems(workflow: &Workflow, file: &WorkflowFile, agents: &[String]) -> Vec<Issue> {
    check(workflow, &file.name, |agent| {
        WorkflowService::is_agent_name(agents, agent)
    })
}

/// The placeholder for the answer `field` of the form of `step`.
fn answer_placeholder(step: &str, field: &str) -> String {
    let (step, field) = (step.to_string(), field.to_string());
    Reference::Answer { step, field }.placeholder()
}

/// Whether a link, a `repeat` or a template names step `id`.
fn is_named(workflow: &Workflow, id: &str) -> bool {
    let repeats =
        |step: &Step| matches!(step, Step::Check { repeat: Some(repeat), .. } if repeat.from == id);
    workflow.links.iter().any(|l| l.from == id || l.to == id)
        || workflow.steps.values().any(repeats)
        || mentions(workflow, &format!("{{{{steps.{id}.output}}}}"))
        || mentions(workflow, &format!("{{{{steps.{id}.answers."))
}

/// Whether a text in which placeholders work holds `template`.
fn mentions(workflow: &Workflow, template: &str) -> bool {
    workflow.steps.values().any(|step| match step {
        Step::Agent { prompt, .. } => prompt.contains(template),
        Step::Command { .. } => false,
        Step::Check { prompt, .. } => prompt.as_ref().is_some_and(|p| p.contains(template)),
        Step::Foreach { items, prompt, .. } => {
            items.contains(template) || prompt.as_ref().is_some_and(|p| p.contains(template))
        }
        Step::Team { context, .. } => context.contains(template),
        Step::Desktop { goal, .. } => goal.contains(template),
        Step::Condition { value, .. } => value.contains(template),
        Step::Ask { message, .. } | Step::Approval { message } => message.contains(template),
    })
}
