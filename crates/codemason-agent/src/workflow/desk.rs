//! How an agent reaches the workflow editor of the desktop app.
//!
//! A [`WorkflowDesk`] takes drafts and lists of changes from the agent's tools
//! ([`crate::tool::workflow_draft`]) and lays them before a person. It has no
//! function that saves, runs, accepts or answers anything, so no tool can be
//! made to do so by its input. [`FORMAT`] is what an agent is told about the
//! file format. [`note`] is what the person decided, sent with their next message.
//! Dependencies: `codemason-workflow` (format, checks and changes),
//! `codemason-types` (messages), `async-trait`, `thiserror`.

use std::path::PathBuf;

use async_trait::async_trait;
use codemason_types::message::{Message, MessagePart, Role};
use codemason_workflow::{Change, Issue, Misfit, Workflow, neutralise_closing_tags};

/// Most steps in a draft or in the result of a proposal. Checking a longer
/// chain is slow. A workflow of a person that has more can still take a proposal
/// that adds none.
pub const MAX_STEPS: usize = 50;

/// Most bytes of text of a draft or of the result of a proposal, with the same
/// exception as [`MAX_STEPS`].
pub const MAX_TEXT: usize = 256 * 1024;

/// Most changes in one proposal. A person has to read them all.
pub const MAX_CHANGES: usize = 200;

/// The open workflow editor, as an agent's tools see it.
#[async_trait]
pub trait WorkflowDesk: Send + Sync {
    /// The open workflows that the folder of `asker` finds, and the draft of its
    /// session that waits.
    ///
    /// # Errors
    /// When the editor is not there or does not answer.
    async fn open_workflows(&self, asker: &Asker) -> Result<DeskView, DeskError>;

    /// Lay a new `workflow` before the person, unsaved. Returns its warnings.
    ///
    /// # Errors
    /// Why it was not handed over; then nothing changed.
    async fn draft(
        &self,
        asker: &Asker,
        name: &str,
        workflow: Workflow,
    ) -> Result<Vec<Issue>, DeskError>;

    /// Lay `changes` to the open workflow `name` before the person, who accepts
    /// or refuses them all. `revision` is that of the text they were made for.
    /// Returns the warnings of the result.
    ///
    /// # Errors
    /// Why they were not handed over; then nothing changed.
    async fn propose(
        &self,
        asker: &Asker,
        name: &str,
        revision: &str,
        changes: Vec<Change>,
    ) -> Result<Vec<Issue>, DeskError>;
}

/// Who asks: the session whose agent called the tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asker {
    /// Id of the session.
    pub session_id: String,
    /// Its folder, which decides which workflows it finds.
    pub working_dir: PathBuf,
}

/// What an agent can see of the editor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeskView {
    /// The open workflows of the asker's folder.
    pub open: Vec<OpenWorkflow>,
    /// Name of the draft of the asker's session that is not open yet.
    pub waiting_draft: Option<String>,
    /// The names a role can use as its agent.
    pub agents: Vec<String>,
}

/// One open workflow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenWorkflow {
    /// Its name.
    pub name: String,
    /// Its text as on screen, with unsaved changes.
    pub text: String,
    /// Whether it has unsaved changes.
    pub is_unsaved: bool,
    /// Its errors and warnings.
    pub issues: Vec<Issue>,
    /// What became of the last proposal of the asker's session, or that one of
    /// another session waits or ended. Of one that was decided only its own session
    /// hears.
    pub proposal: Option<ProposalState>,
}

/// What became of a proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProposalState {
    /// The person has not decided.
    Waiting,
    /// The person accepted it. That does not save the workflow.
    Accepted,
    /// The person refused it.
    Refused,
    /// It ended without a decision, for example because the workflow was closed.
    Ended,
    /// It is not the asker's: one of another session waits for the person, so one
    /// of the asker would be refused.
    OtherSessionWaits,
    /// It is not the asker's: one of another session ended without a decision.
    OtherSessionEnded,
}

/// Why nothing was handed over. The text says what the agent can do about it.
#[derive(Debug, thiserror::Error)]
pub enum DeskError {
    /// There is no editor.
    #[error("the workflow editor is not available; it is only in the desktop app")]
    NotAvailable,
    /// The editor gave no answer in time, and will not act on the request.
    #[error("the workflow editor did not answer, and nothing was handed over; try again later")]
    TimedOut,
    /// A new workflow has the name of another one.
    #[error(
        "the name `{0}` is already used; choose another name, or change that workflow with \
         workflow_propose if it is open"
    )]
    NameUsed(String),
    /// The workflow is not open in the editor.
    #[error("`{0}` is not open in the workflow editor; ask the person to open it")]
    NotOpen(String),
    /// The text is not that of the given revision.
    #[error(
        "the workflow was edited after you read it. Read it again with workflow_read, and make \
         the changes for the new revision"
    )]
    Outdated,
    /// A proposal of another session waits.
    #[error(
        "a proposal from another session waits for this workflow; ask the person to accept or \
         refuse it first"
    )]
    OtherSession,
    /// Over [`MAX_STEPS`] or [`MAX_TEXT`].
    #[error("the workflow is too large: at most {MAX_STEPS} steps and {} KiB of text", MAX_TEXT / 1024)]
    TooLarge,
    /// The open workflow is over a limit already, and would get larger.
    #[error(
        "the open workflow itself is already over the limit of {MAX_STEPS} steps and {} KiB of \
         text; propose only changes that do not make it larger",
        MAX_TEXT / 1024
    )]
    AlreadyTooLarge,
    /// So many changes, more than [`MAX_CHANGES`].
    #[error(
        "the list has {0} changes, and a proposal can have at most {MAX_CHANGES}. Nothing was \
         handed over; make fewer changes, or propose the rest once the person has accepted"
    )]
    TooManyChanges(usize),
    /// The errors that would be new. The text does not list them: they can quote
    /// a workflow file, so whoever shows them marks them as data.
    #[error("the workflow would have errors; correct them and send it again")]
    Invalid(Vec<Issue>),
    /// A change cannot be made.
    #[error("{0}. Nothing was handed over; correct the list and send all of it again")]
    Misfit(#[from] Misfit),
    /// Another reason, in words for the agent.
    #[error("{0}")]
    Refused(String),
}

/// The tag around a [`note`].
pub(crate) const NOTE_TAG: &str = "workflow-editor";

/// One line that tells an agent what became of what it handed over.
///
/// It goes behind what the person types next, as a part of its own of that message.
/// So the first text of a message is always what was typed, and [`drop_notes`] can
/// tell the two apart.
///
/// # Arguments
///
/// * `text` - what the person decided. It cannot end the tag around it.
///
/// # Returns
///
/// The marked line.
pub fn note(text: &str) -> String {
    let text = neutralise_closing_tags(text, NOTE_TAG);
    format!("<{NOTE_TAG}>{text}</{NOTE_TAG}>")
}

/// Leave only what the person typed and attached in a stored `message`.
///
/// What they typed is always the first text of their message, so it stays also when
/// it looks like a [`note`].
///
/// # Arguments
///
/// * `message` - any message. Only one of a person can have notes.
pub fn drop_notes(message: &mut Message) {
    if message.role != Role::User {
        return;
    }
    let is_text = |part: &MessagePart| matches!(part, MessagePart::Text { .. });
    let Some(typed) = message.parts.iter().position(is_text) else {
        return;
    };
    let start = format!("<{NOTE_TAG}>");
    let mut at = 0;
    message.parts.retain(|part| {
        let is_typed = at == typed;
        at += 1;
        is_typed
            || !matches!(part, MessagePart::Text { text } if text.trim_start().starts_with(&start))
    });
}

/// 16 hex digits that depend only on the text.
///
/// # Arguments
///
/// * `text` - the text of a workflow.
///
/// # Returns
///
/// Its FNV-1a hash, which is the same in every process and version. It tells an
/// edited text from the one that was read; it does not protect against forgery.
pub fn revision(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

/// The example as a literal, which `concat!` needs.
macro_rules! format_example {
    () => {
        r#"{
  "version": 1,
  "name": "build-and-review",
  "description": "Build a change, test it, have it reviewed, then ask me.",
  "inputs": { "goal": { "required": true } },
  "roles": {
    "builder": { "agent": "general" },
    "reviewer": { "agent": "general" }
  },
  "limits": { "agent_starts": 20, "minutes": 120, "parallel": 4 },
  "steps": {
    "build": {
      "type": "agent",
      "role": "builder",
      "prompt": "Implement: {{inputs.goal}}\nEarlier review, if any: {{steps.review.output}}"
    },
    "test": { "type": "command", "run": "cargo test", "timeout_secs": 1500 },
    "review": {
      "type": "check",
      "role": "reviewer",
      "prompt": "Does the change meet this goal? {{inputs.goal}}",
      "repeat": { "from": "build", "max_attempts": 3 }
    },
    "accept": { "type": "approval", "message": "Accept this change?" }
  },
  "links": [
    { "from": "build", "on": "done", "to": "test" },
    { "from": "test", "on": "done", "to": "review" },
    { "from": "review", "on": "confirmed", "to": "accept" },
    { "from": "review", "on": "uncertain", "to": "accept" }
  ]
}"#
    };
}

/// A complete workflow without errors or warnings.
pub const FORMAT_EXAMPLE: &str = format_example!();

/// The file format, every kind of change, and [`FORMAT_EXAMPLE`], for an agent.
pub const FORMAT: &str = concat!(
    r#"A workflow is one JSON object. Unknown fields are errors.

- `version`: 1, or 2 when it has a `foreach` or `team` step or `cost_usd`, or 4 when it has a
  `condition`, or 5 when it has an `ask`.
- `name`, and every step id, role name and input name: lowercase letters, digits, `-`, `_`.
- `description`: optional text.
- `inputs`: by name, what the person gives at the start: `required` (true or false) or a
  `default` text.
- `roles`: by name, who does agent work: `agent` (one of the agent names), and optional
  `model` ("provider/model"; leave it out unless the person asks for one).
- `limits`: optional: `agent_starts` (default 50), `minutes` (240), `parallel` (4 steps or
  items at once), `cost_usd` (no default; after it nothing new starts and the run fails).
- `steps`: by id, at most 50. `type` says which kind:
  - `agent`: `role`, `prompt`. Exits: `done`, `failed`.
  - `command`: `run`, a shell command. Exits: `done` (exit code 0), `failed`.
  - `check`: either `role` and `prompt`, or `run`. Exits: `confirmed`, `contradicted`,
    `uncertain`. Optional `repeat`: when contradicted, run again `from` that earlier step up
    to this check, with `max_attempts` (2 to 10) in total.
  - `condition`: compares a value and runs nothing. `value`, one placeholder; optional `field`,
    names separated by `.` in a JSON object; `compare`, one of `is`, `is_not`, `contains`,
    `not_contains`, `more_than`, `at_least`, `less_than`, `at_most`; and `with`, a text or a
    number. Sizes need a number, `contains` needs a text. Of a `command` only stdout counts.
    Case counts. Exits: `yes`, `no`, `uncertain` (it cannot be compared: no such field, or
    not a number).
  - `foreach`: does the same for every item of a list. `items`, one placeholder whose text
    is a JSON array; `max_items` (1 to 500, a longer list fails); optional `parallel`
    (default 1); and either `role` and `prompt`, where `{{item}}` is the item, or `run`,
    which reads the item from the environment variable CODEMASON_ITEM. Exits: `done`,
    `failed` (an item failed; the others still ran). Its output is a JSON array of
    {"item", "exit", "output"}, a list for another `foreach`.
  - `team`: `blueprint`, the name of a team blueprint that the person has (a folder of
    `task-seed.json` and `spawn-prompts.json`; the step does not make blueprints), and
    `context`, the work that every teammate gets, with templates; optional `model` and
    `timeout_secs` (default 3600). A team's leader and teammates count as agent starts.
    Exits: `done` (every task completed and every teammate finished), `failed`.
  - `ask`: shows the person a form. `message`, a question, and `fields`, a list of 1 to 20:
    `name`, `type` (`text`, `number`, `choice` or `yes_no`), and optional `label`, `help`,
    `required` (not for `yes_no`), `default`, and for a choice `options` (2 to 50). Exits:
    `answered`, `declined`. Never ask for a password.
  - `approval`: `message`, a question to the person. Exits: `approved`, `rejected`.
  - `timeout_secs`: optional for `agent` (default 3600), `command`, `check` and `foreach`,
    where it is for each item.
- `links`: `from` a step, `on` one of its exits, `to` the step that runs next.

Rules:
- Steps without an incoming link start first. Links must not form a cycle: use `repeat`.
- A step runs when all links to it are decided and at least one fired.
- An exit without a link ends that path: with success for `done`, `confirmed`, `approved`,
  `answered`, `yes` and `no`; any other fails the run.
- `{{inputs.<name>}}` and `{{steps.<id>.output}}` work in `prompt` and `message`, never in
  `run`. A step can read the steps on a path to it, and the check that repeats it.
- `{{steps.<id>.answers.<field>}}` is one answer of an `ask`, in the same places. A
  `condition` reads it with the output of that step as `value` and its name as `field`.
- All steps share one folder, so do not let two steps that change files run in parallel.
- An agent step starts without this chat: say in its prompt all that it must know.

Example:
"#,
    format_example!(),
    r#"

Changes for workflow_propose, a list of at most 200 that is made in order and as a whole:
- {"op": "add_step", "id": ..., "step": {...}}
- {"op": "set_step", "id": ..., "step": {...}} replaces all of the step: a field that is
  left out, such as `repeat` or `timeout_secs`, is gone.
- {"op": "delete_step", "id": ...} also deletes its links.
- {"op": "rename_step", "from": ..., "to": ...} also changes where it is referred to.
- {"op": "add_link", "from": ..., "on": ..., "to": ...}
- {"op": "delete_link", "from": ..., "on": ..., "to": ...}
- {"op": "set_description", "text": ...}
- {"op": "set_limits", "limits": {...}} replaces all limits: one that is left out gets its
  default (50, 240, 4, no `cost_usd`), not its present value.
- {"op": "set_input", "name": ..., "input": {...}} adds it or replaces all of it: without
  `required` it is optional, and a `default` that is left out is gone.
- {"op": "delete_input", "name": ...}
- {"op": "rename_input", "from": ..., "to": ...}
- {"op": "set_role", "name": ..., "role": {...}} adds it or replaces all of it: a `model`
  that is left out is gone.
- {"op": "delete_role", "name": ...}
- {"op": "rename_role", "from": ..., "to": ...}
"#
);
