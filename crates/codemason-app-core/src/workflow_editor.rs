//! The workflow that is open in the visual editor.
//!
//! A [`Document`] holds the text of one workflow file and what follows from it:
//! the parsed workflow, its drawing and its problems, together with undo, the
//! selection and the fields that hold something unusable. It is pure state: the
//! `App` reads and saves the file, a frontend draws the document.
//!
//! Dependencies: `codemason-workflow` (edits to the text, step positions),
//! `codemason-agent` (the file's identity and the checks before a run).

use std::collections::BTreeMap;

use codemason_agent::workflow::{WorkflowFile, WorkflowService, check};
use codemason_workflow::{
    COLUMN, Edit, EditError, Edited, Issue, Limits, Link, ParseError, ROW, Role, Severity,
    SpliceError, Step, Workflow, apply, free_id, new_text,
};

use crate::workflow_pane::Graph;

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
    /// A question to a person.
    Approval,
}

/// A field that holds something the file cannot store.
#[derive(Debug)]
struct Unfinished {
    /// What was selected when it was typed. The field goes when that goes, or
    /// a field that is no longer shown would block saving for good.
    owner: Selection,
    /// What is wrong with it.
    why: String,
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
    undo: Vec<String>,
    /// Texts to go forward to, the nearest last.
    redo: Vec<String>,
    /// The field whose presses still belong to the latest undo step.
    typing: Option<String>,
    selection: Selection,
    unfinished: BTreeMap<String, Unfinished>,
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
    /// Selecting something else ends typing: a field of the same name there is
    /// another field.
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
    pub fn edit(&mut self, edit: &Edit, field: Option<&str>) -> Result<(), EditError> {
        let Edited { text, workflow } = apply(&self.text, edit)?;
        let same_field = field.is_some() && self.typing.as_deref() == field;
        if !same_field {
            self.end_typing();
        }
        if text == self.text {
            return Ok(());
        }
        if !same_field {
            self.push_undo();
        }
        self.redo.clear();
        self.typing = field.map(str::to_string);
        // Typed back to where it began: undoing that would do nothing visible.
        if self.undo.last() == Some(&text) {
            self.undo.pop();
            self.end_typing();
        }

        if let Edit::RenameStep { from, to } = edit {
            let owners = self.unfinished.values_mut().map(|field| &mut field.owner);
            for selection in owners.chain([&mut self.selection]) {
                selection.rename_step(from, to);
            }
        }
        self.show(text, workflow);
        Ok(())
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

    /// Go back one step; false when there is none.
    ///
    /// Drops unfinished fields, which belonged to the text before.
    pub fn undo(&mut self) -> bool {
        self.end_typing();
        let Some(text) = self.undo.pop() else {
            return false;
        };
        self.redo.push(self.text.clone());
        self.restore(text)
    }

    /// Go forward one step that was undone; false when there is none.
    ///
    /// Drops unfinished fields, which belonged to the text before.
    pub fn redo(&mut self) -> bool {
        self.end_typing();
        let Some(text) = self.redo.pop() else {
            return false;
        };
        self.push_undo();
        self.restore(text)
    }

    /// Whether closing would lose something: the text differs from the saved
    /// text, or a field is unfinished.
    #[must_use]
    pub fn is_unsaved(&self) -> bool {
        self.saved.as_ref() != Some(&self.text) || !self.unfinished.is_empty()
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
    /// Drops unfinished fields. The text counts as unsaved until
    /// [`Self::mark_saved`] says that the file holds it.
    ///
    /// # Errors
    ///
    /// [`ParseError`] when `text` is not a workflow; nothing has changed then.
    pub fn replace_text(&mut self, text: String) -> Result<(), ParseError> {
        let workflow = Workflow::parse(&text)?;
        self.end_typing();
        self.unfinished.clear();
        if text != self.text {
            self.push_undo();
            self.redo.clear();
            self.show(text, workflow);
        }
        Ok(())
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
            StepKind::Approval => Step::Approval {
                message: String::new(),
            },
        };
        let id = self.new_id(step.kind());
        let add = Edit::AddStep {
            id: id.clone(),
            step,
            role: new_role,
            at: (!self.workflow.layout.is_empty()).then(|| self.free_place()),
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
        // A stored position that is not drawn is unusable, so it counts as none.
        let mut positions = self.graph.positions.clone();
        positions.retain(|id, at| self.workflow.layout.get(id) != Some(at));
        positions.insert(id.to_string(), to);
        self.edit(&Edit::MoveSteps(positions), None)
    }

    /// Record that a field holds something that cannot be stored, or no longer.
    ///
    /// Such a field blocks saving and running, so that what it holds is not
    /// dropped unseen. It belongs to what is selected at the first call, and is
    /// dropped when that is deleted.
    ///
    /// # Arguments
    ///
    /// * `field` - its name, as shown to a person and unique in the document.
    /// * `why` - what is wrong with it, or `None` when it is fine.
    pub fn set_unfinished(&mut self, field: &str, why: Option<String>) {
        let Some(why) = why else {
            self.unfinished.remove(field);
            return;
        };
        let owner = match self.unfinished.remove(field) {
            Some(before) => before.owner,
            None => self.selection.clone(),
        };
        self.unfinished
            .insert(field.to_string(), Unfinished { owner, why });
    }

    /// A field that cannot be stored yet, and why. Nothing may be saved while
    /// there is one.
    #[must_use]
    pub fn unfinished(&self) -> Option<(&str, &str)> {
        let (field, unfinished) = self.unfinished.first_key_value()?;
        Some((field, &unfinished.why))
    }

    /// Whether the document is ready to run.
    ///
    /// # Errors
    ///
    /// Why not, for a person: an unfinished field, an error or unsaved changes.
    pub fn can_run(&self) -> Result<(), String> {
        if let Some((field, why)) = self.unfinished() {
            return Err(format!("Finish `{field}` first: {why}"));
        }
        let mut issues = self.issues.iter();
        if let Some(issue) = issues.find(|issue| issue.severity == Severity::Error) {
            let what = issue.step.as_ref().map(|step| format!("`{step}`"));
            let what = what.as_deref().unwrap_or("this");
            return Err(format!("Fix {what} first: {}", issue.message));
        }
        if self.is_unsaved() {
            return Err("Save the changes first".to_string());
        }
        Ok(())
    }

    /// Make the present text the one that undo goes back to.
    fn push_undo(&mut self) {
        if self.undo.len() == UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.undo.push(self.text.clone());
    }

    /// Show a text from undo or redo. Each was shown before, so it parses.
    fn restore(&mut self, text: String) -> bool {
        let Ok(workflow) = Workflow::parse(&text) else {
            return false;
        };
        self.unfinished.clear();
        self.show(text, workflow);
        true
    }

    /// Make `text`, which holds `workflow`, the present text.
    fn show(&mut self, text: String, workflow: Workflow) {
        let before = std::mem::replace(&mut self.workflow, workflow);
        let now = &self.workflow;
        if before.steps != now.steps || before.links != now.links || before.layout != now.layout {
            self.graph = Graph::new(now);
        }
        self.issues = problems(now, &self.file, &self.agents);
        self.text = text;
        self.drop_missing();
    }

    /// Let go of what the workflow no longer has.
    fn drop_missing(&mut self) {
        if !self.selection.exists_in(&self.workflow) {
            self.selection = Selection::Workflow;
        }
        self.unfinished
            .retain(|_, field| field.owner.exists_in(&self.workflow));
    }

    /// A free id for a new step, that nothing left from a deleted step names:
    /// a `repeat` or a template would silently take the new step for it.
    fn new_id(&self, kind: &str) -> String {
        let mut used: Vec<String> = self.workflow.steps.keys().cloned().collect();
        loop {
            let id = free_id(kind, used.iter().map(String::as_str));
            if !is_named(&self.workflow, &id) {
                return id;
            }
            used.push(id);
        }
    }

    /// A place in the leftmost column that is clear of every card.
    fn free_place(&self) -> [f64; 2] {
        let cards = || self.graph.positions.values();
        // Whole points, because that is what is stored.
        let least = |axis: usize| cards().map(|at| at[axis].floor()).reduce(f64::min);
        let (x, mut y) = (least(0).unwrap_or(0.0), least(1).unwrap_or(0.0));
        while cards().any(|at| (at[0] - x).abs() < COLUMN && (at[1] - y).abs() < ROW) {
            y += ROW;
        }
        [x, y]
    }
}

/// The checks before a run, without I/O.
fn problems(workflow: &Workflow, file: &WorkflowFile, agents: &[String]) -> Vec<Issue> {
    check(workflow, &file.name, |agent| {
        WorkflowService::is_agent_name(agents, agent)
    })
}

/// Whether a link, a `repeat` or a template names step `id`.
fn is_named(workflow: &Workflow, id: &str) -> bool {
    let template = format!("{{{{steps.{id}.output}}}}");
    workflow.links.iter().any(|l| l.from == id || l.to == id)
        || workflow.steps.values().any(|step| match step {
            Step::Agent { prompt, .. } => prompt.contains(&template),
            Step::Command { .. } => false,
            Step::Check { prompt, repeat, .. } => {
                prompt.as_ref().is_some_and(|p| p.contains(&template))
                    || repeat.as_ref().is_some_and(|r| r.from == id)
            }
            Step::Approval { message } => message.contains(&template),
        })
}
