//! The transcript block model: a message as a list of blocks.
//!
//! [`message_to_blocks`] splits a [`Message`] into [`TranscriptBlock`]s that a
//! frontend draws with its own widgets: the assistant's text as Markdown
//! source with its top-level fenced code blocks split out as
//! [`TranscriptBlock::Code`], the user's text as plain text, reasoning,
//! images, and tool calls and agent notices as the same styled lines
//! [`crate::message_lines`] renders for them. An Auto-fix wake-up is
//! [`TranscriptBlock::Autofix`], its prompt split into a headline and the rest
//! by [`split_autofix_prompt`]. Blocks carry meaning, not layout; how a block looks is
//! the frontend's choice.
//!
//! [`TranscriptBlock::Question`] and [`TranscriptBlock::QuestionSettled`] are
//! the two question blocks a frontend appends to a session's transcript rather
//! than splits out of a message (spec `userquestion`): the first is an
//! interactive widget for a pending question, the second the non-interactive
//! record that replaces it once it settles.
//!
//! [`TranscriptBlock::Plan`] and [`TranscriptBlock::PlanSettled`] are the same
//! pair for a plan awaiting review (spec `agentui`): the first is the widget
//! that offers the decision, the second the record naming the decision taken.
//! They replace a window modal, so the plan is read where it belongs - in the
//! transcript of the session that produced it.
//!
//! [`TranscriptBlock::Spec`] and [`TranscriptBlock::SpecSettled`] are a third
//! such pair: a `/spec impl` run's progress card and the record that replaces
//! it. A run used to publish a message per task, which restated the same
//! progress once per task; the card says it once, and carries whether the run
//! is still executing or was halted where it could be resumed.
//!
//! [`TranscriptBlock::Workflow`] is the line about a draft or a proposal that an agent
//! handed to the workflow editor. It stays, and says what became of it.
//!
//! Every text a block carries is passed through `sanitize_terminal` first
//! (SEC-080), as the line renderer does.
//!
//! Depends on `codemason-types` (messages, `sanitize_terminal`),
//! `pulldown-cmark` (finding code blocks) and [`crate::message_lines`]
//! (tool-call and notice lines). The question and plan blocks read
//! [`crate::app::QuestionRequest`], [`crate::app::SettledQuestion`] and
//! [`crate::app::PlanDecision`], the workflow block
//! [`crate::app::WorkflowCard`]; `app` does not depend on this module, so the
//! reference is one-way.

use std::collections::HashMap;
use std::hash::BuildHasher;
use std::path::PathBuf;

use codemason_agent::message::{Message, MessagePart, Role, ToolCallStatus};
use codemason_types::sanitize_terminal::sanitize_terminal;

use crate::message_lines::part_lines;
use crate::message_text::{canonical_tool_name, capitalize_tool_name, is_agent_notice};
use crate::permission_preview::{PermissionPreview, permission_preview};
use crate::styled::{StyledLine, ThemeColor};

/// Where a tool call is in its lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolState {
    /// Waiting to run, or running.
    Running,
    /// Finished.
    Done,
    /// Failed.
    Failed,
}

/// The first line of every Auto-fix wake-up prompt
/// (`codemason_agent::autofix`'s `prompt`): `Auto-fix: <what> on <request> ...`.
///
/// A user text starting with it and carrying a blank line after that first line
/// is an Auto-fix wake-up, drawn as one collapsible row (see
/// [`split_autofix_prompt`]).
pub const AUTOFIX_PROMPT_PREFIX: &str = "Auto-fix: ";

/// First line of every research progress message, as emitted by
/// `ResearchProgress::render` and [`crate::deck_progress::DeckTracker::render`]:
/// the header, then the run's name in backticks.
///
/// A frontend that can draw the run itself reads the name from that line and
/// resolves it against its own live tracker
/// ([`App::research_progress`](crate::app::App::research_progress)), rather
/// than re-parsing the log list beneath it. The message stays the record, so
/// the tracker being gone (a new run under the same name) leaves the text to
/// draw.
pub const RESEARCH_PROGRESS_HEADER: &str = "[research] Research Progress";

/// The run name a research progress message names, if `text` is one.
///
/// The message has to open with [`RESEARCH_PROGRESS_HEADER`] and name its run
/// in backticks on that same first line. Anything else - a reply that merely
/// opens the same way, a name carrying a backtick of its own - is not one.
///
/// # Arguments
///
/// * `text` - a message's first text part.
///
/// # Returns
///
/// The run's name, or `None` when `text` is not a research progress message.
#[must_use]
pub fn split_research_progress(text: &str) -> Option<&str> {
    let first = text.lines().next()?;
    let rest = first.strip_prefix(RESEARCH_PROGRESS_HEADER)?;
    let name = rest.strip_prefix(" - `")?.strip_suffix('`')?;
    (!name.is_empty() && !name.contains('`')).then_some(name)
}

/// The `Model` status of one `/tools list` row (spec `metatoolspec` FR-017).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolModelStatus {
    /// In the base set (a core tool or a meta-tool).
    Sent,
    /// Advertised from the first request by `tools.lazy_load.always_load`.
    Pinned,
    /// Appended to the adopted set this epoch by `load_tools`.
    Loaded,
    /// Reachable through `tool_search` and `load_tools`, not advertised.
    Deferred,
    /// Withheld by a filter (the forge family of another hosting system, or
    /// another filter of FR-010).
    NotSent,
}

impl ToolModelStatus {
    /// Parse the `Model` cell's status word, or `None` for anything else.
    #[must_use]
    pub fn parse(cell: &str) -> Option<Self> {
        match cell.trim() {
            "sent" => Some(Self::Sent),
            "pinned" => Some(Self::Pinned),
            "loaded" => Some(Self::Loaded),
            "deferred" => Some(Self::Deferred),
            "not sent" => Some(Self::NotSent),
            _ => None,
        }
    }

    /// The status word the report's `Model` column prints.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::Pinned => "pinned",
            Self::Loaded => "loaded",
            Self::Deferred => "deferred",
            Self::NotSent => "not sent",
        }
    }

    /// Whether the model is offered the tool's definition: `sent`, `pinned`
    /// and `loaded` are advertised, `deferred` and `not sent` are not.
    #[must_use]
    pub const fn sent_to_model(self) -> bool {
        !matches!(self, Self::Deferred | Self::NotSent)
    }

    /// The colour a status word is drawn in (FR-037): `not sent` is the error
    /// colour, `deferred` the warning colour, `pinned` and `loaded` muted, and
    /// `sent` the default text colour (`None`).
    #[must_use]
    pub const fn colour(self) -> Option<ThemeColor> {
        match self {
            Self::Sent => None,
            Self::Pinned | Self::Loaded => Some(ThemeColor::Muted),
            Self::Deferred => Some(ThemeColor::Warning),
            Self::NotSent => Some(ThemeColor::Error),
        }
    }

    /// The colour the tool's *name* is drawn in (FR-017): withheld names keep
    /// the error colour and deferred names take a distinct, non-error colour;
    /// every advertised tool keeps the default colour.
    #[must_use]
    pub const fn name_colour(self) -> Option<ThemeColor> {
        match self {
            Self::NotSent => Some(ThemeColor::Error),
            Self::Deferred => Some(ThemeColor::Warning),
            Self::Sent | Self::Pinned | Self::Loaded => None,
        }
    }
}

/// One row of a `/tools list` report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolListRow {
    /// The tool's registered name.
    pub name: String,
    /// The `Model` column's status (spec `metatoolspec` FR-017).
    pub status: ToolModelStatus,
    /// Whether the model is offered the tool, read from the `Model` column.
    pub sent_to_model: bool,
    /// The bundle that owns the tool, when the report names it.
    ///
    /// The flat `/tools list` record (FR-040) has no bundle column, so this is
    /// `None` from the record alone; a grouped view fills it from the adopted
    /// set's catalogue.
    pub bundle: Option<String>,
    /// Where the tool comes from: `internal`, `mcp:<id>` or `plugin:<id>`.
    pub source: String,
    /// The tool's one-line description.
    pub description: String,
}

/// Split a `/tools list` report into its rows.
///
/// The report is `From: /tools`, a `Tools (N total):` line, then a Markdown
/// table whose columns are the tool's name, its `Model` column (`sent`,
/// `pinned`, `loaded`, `deferred` or `not sent`), its source and its
/// description. Anything that does not hold that shape - the `/tools help`
/// page, a usage warning, prose that merely quotes the header, or a `Model`
/// cell outside the five status words - yields `None`, so it is left as
/// Markdown.
///
/// # Arguments
///
/// * `text` - an assistant message's text.
///
/// # Returns
///
/// One [`ToolListRow`] per table row, or `None` when `text` is not a report.
#[must_use]
pub fn split_tool_list(text: &str) -> Option<Vec<ToolListRow>> {
    let mut lines = text.lines();
    if lines.next()?.trim() != "From: /tools" {
        return None;
    }
    let mut lines = lines.skip_while(|line| !line.starts_with("Tools ("));
    lines.next()?;
    // The optional FR-035 summary line sits between the header and the table;
    // the table header is the first `|`-prefixed line, whatever precedes it.
    let header = lines.find(|line| line.trim_start().starts_with('|'))?;
    let headers = table_cells(header);
    let column = |name: &str| headers.iter().position(|cell| cell == name);
    let (name_column, model_column, source_column, description_column) = (
        column("Tool")?,
        column("Model")?,
        column("Source")?,
        column("Description")?,
    );
    // The delimiter row (`| --- | --- | ... |`) separates the header from the
    // rows; a table without one is not the report's table.
    if !lines.next()?.trim().starts_with('|') {
        return None;
    }
    let mut rows = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        if !trimmed.starts_with('|') {
            break;
        }
        let cells = table_cells(trimmed);
        if cells.len() != headers.len() {
            break;
        }
        let cell = |index: usize| cells.get(index).cloned().unwrap_or_default();
        let status = ToolModelStatus::parse(&cell(model_column))?;
        rows.push(ToolListRow {
            name: cell(name_column),
            status,
            sent_to_model: status.sent_to_model(),
            bundle: None,
            source: cell(source_column),
            description: cell(description_column),
        });
    }
    (!rows.is_empty()).then_some(rows)
}

/// The cells of one Markdown table row, un-escaped.
///
/// A `\|` is a literal bar inside a cell, not a column boundary (the same
/// escape [`codemason_types::mdtable::cell`] writes), so a description holding
/// a bar keeps its own column.
fn table_cells(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let inner = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.clone().next() == Some('|') {
            current.push('|');
            chars.next();
        } else if c == '|' {
            cells.push(current.trim().to_string());
            current.clear();
        } else {
            current.push(c);
        }
    }
    cells.push(current.trim().to_string());
    cells
}

/// What a permission card shows besides its detail, taken from the request:
/// who asked, the note of the call and the preview of its change or command.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PermissionDetails {
    /// The sub-agent that asked, when one did.
    pub subagent: Option<String>,
    /// The workflow step that asked, when one did.
    pub workflow_step: Option<String>,
    /// The note the agent gave for the call, sanitised.
    pub note: Option<String>,
    /// The full command or the file changes the call will make, when known.
    pub preview: Option<PermissionPreview>,
    /// Seconds until the request expires; 0 once it has.
    pub remaining_secs: u64,
    /// How many requests the session has waiting, with this one.
    pub queued: usize,
}

impl PermissionDetails {
    /// The details of `request`, read from its metadata and the working
    /// directory for its preview.
    ///
    /// # Arguments
    ///
    /// * `request` - the permission request the agent published.
    /// * `cwd` - the working directory the preview of the call is read from.
    /// * `queued` - how many requests the session has waiting, with this one.
    ///
    /// # Returns
    ///
    /// The details; a field the request does not carry is `None`.
    #[must_use]
    pub fn of(
        request: &codemason_agent::permission::PermissionRequest,
        cwd: &std::path::Path,
        queued: usize,
    ) -> Self {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let seconds = |key: &str| {
            request
                .metadata
                .get(key)
                .and_then(serde_json::Value::as_u64)
        };
        let asked_at = seconds("created_at").unwrap_or(now);
        let timeout = seconds("timeout_secs")
            .unwrap_or(codemason_types::event::DEFAULT_PERMISSION_TIMEOUT_SECS);
        let text = |key: &str| {
            request
                .metadata
                .get(key)
                .and_then(serde_json::Value::as_str)
                .map(|value| sanitize_terminal(value).into_owned())
        };
        Self {
            subagent: text("subagent"),
            workflow_step: text("workflow_step"),
            note: request.metadata["tool_call"]["note"]
                .as_str()
                .map(|note| sanitize_terminal(note).into_owned()),
            preview: permission_preview(request, cwd),
            remaining_secs: timeout.saturating_sub(now.saturating_sub(asked_at)),
            queued,
        }
    }
}

/// One block of a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscriptBlock {
    /// Markdown source: the assistant's text, or a compaction summary, less
    /// its top-level code blocks.
    Markdown(String),
    /// A top-level code block of the assistant's Markdown.
    Code {
        /// The language named after the opening fence (its first word), if
        /// any.
        lang: Option<String>,
        /// The code, without the fences or a final newline.
        text: String,
    },
    /// Text shown as written: what the user typed.
    Plain(String),
    /// An Auto-fix wake-up: the prompt the Auto-fix watcher sends the session
    /// when CI fails, the branch conflicts or a reviewer comments
    /// (`codemason_agent::autofix`), split into its first line and the rest.
    ///
    /// A frontend draws it as one collapsible row - the headline, with a
    /// disclosure control at the row's end - that opens to `details`. It starts
    /// collapsed: wake-ups arrive repeatedly during a working day and the
    /// transcript has to stay scannable, while one click reveals the whole
    /// prompt.
    Autofix {
        /// The prompt's first line: what happened, on which request. One line
        /// by construction ([`split_autofix_prompt`] rejects a headline
        /// carrying a newline), so a renderer may truncate it at the row's edge
        /// without hiding a continuation.
        headline: String,
        /// The rest of the prompt: the quoted details and the ask, verbatim.
        details: String,
    },
    /// Styled lines a frontend draws as they carry meaning per span: an agent
    /// notice.
    Notice(Vec<StyledLine>),
    /// A `/tools list` report, as the grouped four-column table
    /// ([`crate::tool_list_view::ToolTableView`]): the bundle sections, their
    /// rows with the Tool / Status / Source / Summary columns, and the FR-035
    /// summary line, built once from the report's rows (FR-037, FR-040).
    ToolList(Box<crate::tool_list_view::ToolTableView>),
    /// A tool call: its header and result lines, and its status label
    /// (`"<Tool>: <status>"`, for assistive technology).
    Tool {
        /// The call's lines, from [`part_lines`].
        lines: Vec<StyledLine>,
        /// `"<Tool>: <status>"`.
        status_label: String,
        /// The tool's name as called.
        name: String,
        /// Where the call is in its lifecycle.
        state: ToolState,
        /// How long the call ran, once it finished.
        duration_ms: Option<u64>,
    },
    /// A run of tool calls and reasoning folded into one row (see
    /// [`crate::activity::group_activity`]).
    Activity(crate::activity::ActivityGroup),
    /// The changes a finished edit call made to one file, after its
    /// [`TranscriptBlock::Tool`] block.
    Diff(crate::diff_view::FileDiff),
    /// The model's reasoning, as styled lines (narrated tool-call markup
    /// already removed).
    Thinking(Vec<StyledLine>),
    /// An attached image, or one that a tool gave.
    Image {
        /// The file name, or the type and size, shown for it.
        name: String,
        /// Where the image is stored.
        path: PathBuf,
    },
    /// A pending question, drawn as an interactive widget inside the
    /// transcript of the session that asked it (spec `userquestion` FR-001,
    /// FR-002).
    ///
    /// The block is a snapshot of what to draw, not the pending entry itself:
    /// the entry's draft, selection and answer-delay stamp belong to the
    /// session's question list (FR-003), while the widget only needs to know
    /// what was asked and how it may be answered.
    Question {
        /// The request id an answer must carry back to the agent.
        request_id: String,
        /// The question text as the agent asked it.
        question: String,
        /// One row per option, empty for a free-text question.
        options: Vec<String>,
        /// The resolved default option's index, the one it starts on and a
        /// timeout answers with (FR-024); `None` when there are no options.
        default_index: Option<usize>,
        /// Absolute wall-clock deadline (Unix milliseconds) at which the
        /// question settles on its own; `None` when the request carried no
        /// deadline. Every question arriving through
        /// [`App::handle_event`](crate::app::App::handle_event) is timed (spec
        /// `userquestion` FR-019, FR-031).
        expire_at_ms: Option<u64>,
        /// Whether the typed answer is a credential, to be masked rather than
        /// painted in clear text (FR-021).
        secret: bool,
    },
    /// A permission request awaiting the person, drawn as a card in the
    /// transcript of the session that asked, anchored where the request
    /// arrived, with the answers Allow, Deny and Allow always.
    Permission {
        /// The request id the answer must carry back.
        request_id: String,
        /// The permission being asked for, as the agent named it.
        permission: String,
        /// The first pattern of the request: what the call will do.
        detail: String,
        /// What the card shows beside the detail: who asked, the note of the
        /// call and the preview of the change or command.
        details: PermissionDetails,
    },
    /// A question that is no longer pending, drawn as a non-interactive
    /// settled record naming what was asked, the answer that was sent and how
    /// it ended (spec `userquestion` FR-005).
    QuestionSettled {
        /// The request id that settled, so a renderer holding a stale request
        /// can find the record that replaced it (FR-030).
        request_id: String,
        /// The question text as the agent asked it.
        question: String,
        /// The answer that was published. Empty for a secret question, whose
        /// text is deliberately not recorded (FR-021).
        response: String,
        /// How the question ended.
        outcome: crate::app::QuestionOutcome,
        /// Whether the answer was a credential, so only the fact that the
        /// question was answered is shown (FR-021).
        secret: bool,
    },
    /// A plan awaiting review, drawn as an interactive widget inside the
    /// transcript of the session that produced it (spec `agentui`).
    ///
    /// A plan is the one block the user has to act on once a turn ends, so it
    /// lives where the plan is read rather than in a window modal that hides
    /// the transcript it belongs to.
    Plan {
        /// The plan text as the plan agent wrote it.
        text: String,
    },
    /// A plan that is no longer awaiting review, drawn as a non-interactive
    /// record naming the decision taken.
    PlanSettled {
        /// The decision the reader took.
        decision: crate::app::PlanDecision,
    },
    /// What an agent handed to the workflow editor, drawn as a card.
    Workflow {
        /// Which one, and what became of it.
        card: crate::app::WorkflowCard,
        /// How what it is about is open.
        workflow: crate::app::CardWorkflow,
    },
    /// A `/spec impl` run in progress, drawn as a progress card where the run
    /// was asked for.
    ///
    /// A run publishes one message per task, which is what the card replaces:
    /// the reader sees one card whose bar and rows move, instead of a line of
    /// chatter per task telling them what the card says.
    Spec {
        /// The spec being implemented.
        spec_id: String,
        /// The run's tasks, in execution order.
        tasks: Vec<SpecTaskRow>,
        /// 1-based rank of the task being worked on.
        current_rank: usize,
        /// How many tasks the run executes.
        total: usize,
        /// Whether the session is halted rather than executing.
        ///
        /// A turn stopped with `Stop` leaves the run - and the driver that
        /// resumes it - in place, but nothing is executing, so the task the
        /// run stopped at is not `running` and the card must not draw it as if
        /// it were.
        halted: bool,
    },
    /// A `/spec impl` run that has ended, drawn as a one-line record where its
    /// progress card stood.
    SpecSettled {
        /// The spec the run implemented.
        spec_id: String,
        /// How many tasks completed.
        done: usize,
        /// How many tasks the run meant to execute.
        total: usize,
        /// How the run ended.
        outcome: crate::app::SpecOutcome,
    },
    /// A research run's progress message (`ResearchProgress::render`).
    ///
    /// The body is an ASCII log of the run's phases, which a frontend with a
    /// live tracker can draw as a card instead - a rail of phases, one
    /// activity line and the counters, with the log one click away. The block
    /// carries the run's *name* rather than a snapshot, because the tracker in
    /// [`App::research_progress`](crate::app::App::research_progress) is the
    /// one source of truth; `part_block` keeps the message text beside it so
    /// a frontend that no longer holds the run has the log to fall back on.
    ResearchRun {
        /// The run's name, as the message's first line spells it.
        name: String,
        /// The message verbatim: the log the card stands in for.
        text: String,
    },
}

/// Where one task of a spec run stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SpecTaskState {
    /// The task finished.
    Done,
    /// The task the run is working on.
    Current,
    /// A task the run has not reached.
    Pending,
}

impl SpecTaskState {
    /// The state's name, for a row's trailing column and for assistive
    /// technology.
    ///
    /// # Returns
    ///
    /// `"done"`, `"running"` or `"pending"`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Current => "running",
            Self::Pending => "pending",
        }
    }

    /// The state's name as a halted run reports it: the task the run stopped
    /// at is `"paused"`, because nothing is executing while the session is
    /// halted. Every other state reads as [`Self::label`] does.
    ///
    /// # Returns
    ///
    /// `"done"`, `"paused"` or `"pending"`.
    #[must_use]
    pub const fn paused_label(self) -> &'static str {
        match self {
            Self::Current => "paused",
            Self::Done | Self::Pending => self.label(),
        }
    }
}

/// What a halted run's card says about itself: the run is not going to
/// continue on its own, and how to make it.
///
/// A halted run keeps its driver so `/resume` can continue it, which is why
/// the card still lists its tasks; naming the command is what turns a stalled
/// card into a next action.
pub const SPEC_HALTED_NOTE: &str = "paused - /resume to continue";

/// The next action a run that implemented every task offers: completed tasks
/// are the agent's own word, so the record names the command that checks the
/// code against the spec. A card shows the spec id beside it; the transcript
/// text adds the id to the command.
pub const SPEC_CONVERGE_HINT: &str = "next: /spec converge checks the code against the spec";

/// One task row of a spec run's progress card.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SpecTaskRow {
    /// The task's id, e.g. `T-003`.
    pub id: String,
    /// Its title, as PLAN.md names it. Empty when the runner no longer holds
    /// the task.
    pub title: String,
    /// Where the task stands.
    pub state: SpecTaskState,
}

impl TranscriptBlock {
    /// The block's text without styling, one line per line, for copying and
    /// for assistive technology.
    #[must_use]
    pub fn plain_text(&self) -> String {
        match self {
            Self::Markdown(text) | Self::Plain(text) | Self::Code { text, .. } => text.clone(),
            Self::Autofix { headline, details } => format!("{headline}\n\n{details}"),
            Self::ResearchRun { text, .. } => text.clone(),
            Self::Notice(lines) | Self::Thinking(lines) | Self::Tool { lines, .. } => lines
                .iter()
                .map(StyledLine::text)
                .collect::<Vec<_>>()
                .join("\n"),
            Self::ToolList(view) => view.plain_text(),
            Self::Image { name, .. } => format!("[image: {name}]"),
            Self::Activity(group) => group.summary.label(),
            Self::Diff(diff) => {
                let mut text = diff.path.clone();
                for hunk in &diff.hunks {
                    text.push('\n');
                    text.push_str(&hunk.header);
                    for line in &hunk.lines {
                        let mark = match line.kind {
                            crate::diff_view::DiffLineKind::Context => ' ',
                            crate::diff_view::DiffLineKind::Added => '+',
                            crate::diff_view::DiffLineKind::Removed => '-',
                        };
                        text.push('\n');
                        text.push(mark);
                        text.push_str(&line.text);
                    }
                }
                text
            }
            Self::Question {
                question, options, ..
            } => question_lines(question, options),
            Self::QuestionSettled {
                question,
                response,
                outcome,
                secret,
                ..
            } => {
                let answer = if *secret {
                    "(secret answer, not shown)"
                } else {
                    response.as_str()
                };
                format!("{question}\nAnswer: {answer}\n{}", outcome.label())
            }
            Self::Permission {
                permission, detail, ..
            } => format!("Permission required: {permission}\n{detail}"),
            Self::Plan { text } => text.clone(),
            Self::PlanSettled { decision } => {
                format!("Plan decided: {}", decision.label())
            }
            Self::Workflow { card, workflow } => {
                let name = sanitize_terminal(&card.name);
                card.state.sentence(&name, *workflow)
            }
            Self::Spec {
                spec_id,
                tasks,
                current_rank,
                total,
                halted,
            } => {
                let mut text = format!("Spec progress: {spec_id} ({current_rank}/{total})");
                for task in tasks {
                    text.push('\n');
                    text.push_str(&format!(
                        "{} {} ({})",
                        task.id,
                        task.title,
                        if *halted {
                            task.state.paused_label()
                        } else {
                            task.state.label()
                        }
                    ));
                }
                if *halted {
                    text.push('\n');
                    text.push_str(SPEC_HALTED_NOTE);
                }
                text
            }
            Self::SpecSettled {
                spec_id,
                done,
                total,
                outcome,
            } => {
                let mut text = format!(
                    "Spec settled: {spec_id} ({done}/{total}) {}",
                    outcome.label()
                );
                if *outcome == crate::app::SpecOutcome::Implemented {
                    text.push_str(&format!(
                        "\nnext: /spec converge {spec_id} checks the code against the spec"
                    ));
                }
                text
            }
        }
    }

    /// The pending-question block for `request`, for a frontend to draw as an
    /// interactive widget (spec `userquestion` FR-002).
    ///
    /// The request's text and options are sanitised like every other block's
    /// text (SEC-080), and the default is the request's *resolved* default, so
    /// the marker the widget shows and the answer a timeout sends cannot
    /// disagree (FR-024).
    ///
    /// # Arguments
    ///
    /// * `request` - the question the agent published.
    ///
    /// # Returns
    ///
    /// A [`TranscriptBlock::Question`] snapshot of it.
    #[must_use]
    pub fn question(request: &crate::app::QuestionRequest) -> Self {
        let options: Vec<String> = request
            .options
            .iter()
            .map(|option| sanitize_terminal(option).into_owned())
            .collect();
        let default_index = (!options.is_empty()).then(|| request.resolved_default_index());
        Self::Question {
            request_id: request.id.clone(),
            question: sanitize_terminal(&request.question).into_owned(),
            options,
            default_index,
            expire_at_ms: request.expire_at_ms,
            secret: request.secret,
        }
    }

    /// The permission card for `request`, drawn in the transcript of the session
    /// that asked.
    ///
    /// # Arguments
    ///
    /// * `request` - the permission request the agent published.
    /// * `cwd` - the working directory the preview of the call is read from.
    /// * `queued` - how many requests the session has waiting, with this one.
    ///
    /// # Returns
    ///
    /// A [`TranscriptBlock::Permission`] of it.
    #[must_use]
    pub fn permission(
        request: &codemason_agent::permission::PermissionRequest,
        cwd: &std::path::Path,
        queued: usize,
    ) -> Self {
        Self::Permission {
            request_id: request.id.clone(),
            permission: sanitize_terminal(&request.permission).into_owned(),
            detail: request
                .patterns
                .first()
                // Written out, not taken away: what is allowed must read as what runs.
                .map(|pattern| codemason_agent::workflow::render::visible(pattern))
                .unwrap_or_default(),
            details: PermissionDetails::of(request, cwd, queued),
        }
    }

    /// The settled-record block for `record`, to replace a question that is no
    /// longer pending (spec `userquestion` FR-005).
    ///
    /// # Arguments
    ///
    /// * `record` - the settled record its session kept.
    ///
    /// # Returns
    ///
    /// A [`TranscriptBlock::QuestionSettled`] snapshot of it. A secret
    /// answer's text is carried as the record holds it - empty - so nothing
    /// here can put a password in the transcript (FR-021).
    #[must_use]
    pub fn question_settled(record: &crate::app::SettledQuestion) -> Self {
        Self::QuestionSettled {
            request_id: record.request_id.clone(),
            question: sanitize_terminal(&record.question).into_owned(),
            response: sanitize_terminal(&record.response).into_owned(),
            outcome: record.outcome,
            secret: record.secret,
        }
    }

    /// The pending-plan block for a plan awaiting review, for a frontend to
    /// draw as an interactive widget (spec `agentui`).
    ///
    /// # Arguments
    ///
    /// * `text` - the plan text the plan agent wrote.
    ///
    /// # Returns
    ///
    /// A [`TranscriptBlock::Plan`] snapshot of it, sanitised like every other
    /// block's text (SEC-080).
    #[must_use]
    pub fn plan(text: &str) -> Self {
        Self::Plan {
            text: sanitize_terminal(text).into_owned(),
        }
    }

    /// The settled-record block for a plan whose review has finished.
    ///
    /// # Arguments
    ///
    /// * `decision` - the decision the reader took.
    ///
    /// # Returns
    ///
    /// A [`TranscriptBlock::PlanSettled`] naming it.
    #[must_use]
    pub fn plan_settled(decision: crate::app::PlanDecision) -> Self {
        Self::PlanSettled { decision }
    }

    /// The block of a draft or a proposal of a workflow.
    ///
    /// # Arguments
    ///
    /// * `card` - the line that its session kept.
    /// * `workflow` - how what it is about is open.
    ///
    /// # Returns
    ///
    /// A [`TranscriptBlock::Workflow`] of it. The name is as the agent gave it, so that
    /// the card can write hidden characters out; [`Self::plain_text`] sanitises it
    /// (SEC-080).
    #[must_use]
    pub fn workflow(card: &crate::app::WorkflowCard, workflow: crate::app::CardWorkflow) -> Self {
        Self::Workflow {
            card: card.clone(),
            workflow,
        }
    }

    /// The progress-card block of a `/spec impl` run.
    ///
    /// # Arguments
    ///
    /// * `state` - the run's live state: what it implements, which tasks it
    ///   executes and how far it has come.
    /// * `halted` - whether the session is halted, which the card reports as a
    ///   paused run rather than one that is executing.
    ///
    /// # Returns
    ///
    /// A [`TranscriptBlock::Spec`] snapshot of it, sanitised like every other
    /// block's text (SEC-080).
    #[must_use]
    pub fn spec(state: &crate::app::SpecImplState, halted: bool) -> Self {
        let tasks = state
            .task_rows()
            .into_iter()
            .map(|row| SpecTaskRow {
                id: sanitize_terminal(&row.id).into_owned(),
                title: sanitize_terminal(&row.title).into_owned(),
                state: row.state,
            })
            .collect();
        Self::Spec {
            spec_id: sanitize_terminal(&state.spec_id).into_owned(),
            tasks,
            current_rank: state.current_rank,
            total: state.total,
            halted,
        }
    }

    /// The settled-record block of a `/spec impl` run that has ended.
    ///
    /// # Arguments
    ///
    /// * `record` - the record its session kept.
    ///
    /// # Returns
    ///
    /// A [`TranscriptBlock::SpecSettled`] naming the outcome.
    #[must_use]
    pub fn spec_settled(record: &crate::app::SettledSpec) -> Self {
        Self::SpecSettled {
            spec_id: sanitize_terminal(&record.spec_id).into_owned(),
            done: record.done,
            total: record.total,
            outcome: record.outcome.clone(),
        }
    }
}

/// A pending question's text: the question, then its options one per line.
///
/// The default marker is not part of the text, so a copy of the block reads as
/// the question the agent asked rather than as the widget's decoration.
fn question_lines(question: &str, options: &[String]) -> String {
    let mut text = question.to_string();
    for option in options {
        text.push('\n');
        text.push_str("  ");
        text.push_str(option);
    }
    text
}

/// Split `msg` into blocks, one or more per part, in part order.
///
/// # Arguments
///
/// * `msg` - the message.
/// * `tool_step_map` - the `[step.substep]` tag of each tool call id.
/// * `cwd` - the working directory tool-call paths are shown relative to.
///
/// # Returns
///
/// The message's blocks. The assistant's text is [`TranscriptBlock::Markdown`]
/// with each top-level code block as a [`TranscriptBlock::Code`] between the
/// Markdown around it (an agent notice is [`TranscriptBlock::Notice`]), the
/// user's text [`TranscriptBlock::Plain`], and a compaction summary Markdown.
/// A finished edit call is followed by a [`TranscriptBlock::Diff`] per file
/// it changed. Text that is empty after trimming produces no block.
pub fn message_to_blocks<S: BuildHasher>(
    msg: &Message,
    tool_step_map: &HashMap<String, (String, u32, u32), S>,
    cwd: &str,
) -> Vec<TranscriptBlock> {
    message_to_blocks_with_view(msg, tool_step_map, cwd, None)
}

/// Split `msg` into blocks, reusing a prebuilt `/tools list` view when one is
/// supplied (spec `metatoolspec` NFR-005).
///
/// The `/tools list` command builds the [`ToolTableView`](crate::tool_list_view::ToolTableView)
/// beside its Markdown record, once per command; passing that view here means
/// the GUI block reuses it (with the bundle sections the record's flat rows do
/// not carry) instead of rebuilding it from the record rows.
///
/// # Arguments
///
/// * `msg` - the message.
/// * `tool_step_map` - the `[step.substep]` tag of each tool call id.
/// * `cwd` - the working directory tool-call paths are shown relative to.
/// * `tool_list_view` - the view built for this message by `/tools list`, if
///   any.
///
/// # Returns
///
/// The message's blocks, as [`message_to_blocks`].
pub fn message_to_blocks_with_view<S: BuildHasher>(
    msg: &Message,
    tool_step_map: &HashMap<String, (String, u32, u32), S>,
    cwd: &str,
    tool_list_view: Option<&crate::tool_list_view::ToolTableView>,
) -> Vec<TranscriptBlock> {
    msg.parts
        .iter()
        .flat_map(|part| {
            let block = part_block(&msg.role, part, tool_step_map, cwd, tool_list_view);
            let diffs = match part {
                // A dry run reports the change without making it.
                MessagePart::ToolCall { tool, state, .. }
                    if state.status == ToolCallStatus::Completed
                        && !crate::diff_view::is_dry_run(&state.input) =>
                {
                    crate::diff_view::diffs_from_tool_input(tool, &state.input)
                }
                MessagePart::ToolCall { .. }
                | MessagePart::Text { .. }
                | MessagePart::Reasoning { .. }
                | MessagePart::Image(_) => Vec::new(),
            };
            let output = match part {
                MessagePart::ToolCall { state, .. } => state.output.as_ref(),
                MessagePart::Text { .. }
                | MessagePart::Reasoning { .. }
                | MessagePart::Image(_) => None,
            };
            // Under the call that gave them, drawn like an attached picture.
            let pictures = codemason_tools_core::tool_image::images_of(output);
            block
                .into_iter()
                .chain(pictures.into_iter().map(|it| TranscriptBlock::Image {
                    name: codemason_tools_core::tool_image::note(&it),
                    path: it.path,
                }))
                .chain(diffs.into_iter().map(TranscriptBlock::Diff))
        })
        .flat_map(|block| match block {
            TranscriptBlock::Markdown(text) => split_code_blocks(&text),
            other => vec![other],
        })
        .collect()
}

/// Split Markdown into its top-level code blocks and the Markdown between
/// them.
///
/// A code block inside a list item or block quote stays in its Markdown, so
/// the list or quote is not cut in two. An unclosed fence (a reply still
/// streaming) is a code block up to the end of the text, as CommonMark
/// reads it. Once a code block is split out, the message's link reference
/// definitions are appended to each Markdown fragment, so a reference link
/// still resolves when its definition is on the other side of the code.
///
/// # Returns
///
/// The blocks in source order; Markdown that is only whitespace is dropped.
#[must_use]
pub fn split_code_blocks(markdown: &str) -> Vec<TranscriptBlock> {
    use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    // Each Markdown fragment is parsed on its own, so a reference link
    // (`[docs][d]`) on one side of a code block needs the definitions from
    // the whole message: they are appended to every fragment once a code
    // block is split out (a definition renders as nothing).
    let definitions: Vec<&str> = Parser::new_ext(markdown, options)
        .reference_definitions()
        .iter()
        .filter_map(|(_, def)| markdown.get(def.span.clone()))
        .map(str::trim)
        .collect();
    let mut blocks = Vec::new();
    let mut split = false;
    let push_markdown = |blocks: &mut Vec<TranscriptBlock>, text: &str, split: bool| {
        if text.trim().is_empty() {
            return;
        }
        let mut text = text.trim_matches('\n').to_string();
        if split && !definitions.is_empty() {
            text.push_str("\n\n");
            text.push_str(&definitions.join("\n"));
        }
        blocks.push(TranscriptBlock::Markdown(text));
    };
    let mut depth = 0usize;
    let mut copied_to = 0usize;
    let mut code: Option<(Option<String>, String, usize)> = None;
    let parser = Parser::new_ext(markdown, options);
    for (event, range) in parser.into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(kind)) if depth == 0 => {
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => info
                        .split_whitespace()
                        .next()
                        .map(str::to_string)
                        .filter(|l| !l.is_empty()),
                    CodeBlockKind::Indented => None,
                };
                code = Some((lang, String::new(), range.start));
            }
            Event::Text(text) if code.is_some() => {
                if let Some((_, body, _)) = code.as_mut() {
                    body.push_str(&text);
                }
            }
            Event::End(TagEnd::CodeBlock) if code.is_some() => {
                if let Some((lang, body, start)) = code.take() {
                    split = true;
                    push_markdown(&mut blocks, &markdown[copied_to..start], split);
                    let text = body.strip_suffix('\n').unwrap_or(&body).to_string();
                    blocks.push(TranscriptBlock::Code { lang, text });
                    copied_to = range.end;
                }
            }
            Event::Start(_) => depth += 1,
            Event::End(_) => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    push_markdown(&mut blocks, &markdown[copied_to..], split);
    blocks
}

/// Split an Auto-fix wake-up prompt into its first line and the rest.
///
/// The prompt's shape is fixed by `codemason_agent::autofix`'s `prompt`: a first
/// line starting [`AUTOFIX_PROMPT_PREFIX`] naming what happened and on which
/// request, a blank line, then the quoted details and the ask. A text that
/// starts with the prefix but has no blank line after its first line is an
/// ordinary user message that merely begins the same way, a headline carrying a
/// newline is not the prompt's single-line headline, and a text without the
/// prefix is never a wake-up.
///
/// # Arguments
///
/// * `text` - the already-sanitised user text.
///
/// # Returns
///
/// `Some((headline, details))` for a wake-up prompt; `None` otherwise. The
/// headline is the prompt's whole first line, prefix included, so a frontend
/// drawing it names what happened rather than orphaning the feature that woke
/// the session; `details` is everything after the blank line. Both are returned
/// verbatim, whitespace included, so `headline + "\n\n" + details` writes the
/// original prompt back and `plain_text` loses nothing.
#[must_use]
pub fn split_autofix_prompt(text: &str) -> Option<(&str, &str)> {
    let (headline, details) = text.split_once("\n\n")?;
    // The prompt's first line is ONE line. A headline carrying a newline is
    // some other text that merely opens the same way - a user's own message,
    // or a forge title with a line break in it - and splitting it would hide
    // its continuation inside a header truncated at the row's edge. Keep such
    // a text `Plain`, fully visible.
    if headline.contains('\n') {
        return None;
    }
    if headline
        .strip_prefix(AUTOFIX_PROMPT_PREFIX)?
        .trim()
        .is_empty()
    {
        return None;
    }
    // Trimming is only the emptiness test: the slices go back as they came, so
    // a prompt's own trailing spaces and final newline survive the split.
    if details.trim().is_empty() {
        return None;
    }
    Some((headline, details))
}

/// The block of one part, or `None` for an empty text part.
fn part_block<S: BuildHasher>(
    role: &Role,
    part: &MessagePart,
    tool_step_map: &HashMap<String, (String, u32, u32), S>,
    cwd: &str,
    tool_list_view: Option<&crate::tool_list_view::ToolTableView>,
) -> Option<TranscriptBlock> {
    let lines = || {
        let mut lines = part_lines(role, part, tool_step_map, cwd);
        while lines
            .last()
            .is_some_and(|l| l.spans.iter().all(|s| s.text.trim().is_empty()))
        {
            lines.pop();
        }
        lines
    };
    match part {
        MessagePart::Text { text } => {
            if *role == Role::Assistant && is_agent_notice(text) {
                return Some(TranscriptBlock::Notice(lines()));
            }
            let text = sanitize_terminal(text);
            if text.trim().is_empty() {
                return None;
            }
            let text = text.into_owned();
            Some(match role {
                Role::User => match split_autofix_prompt(&text) {
                    Some((headline, details)) => TranscriptBlock::Autofix {
                        headline: headline.to_string(),
                        details: details.to_string(),
                    },
                    None => TranscriptBlock::Plain(text),
                },
                Role::Assistant | Role::Compaction => match split_research_progress(&text) {
                    Some(name) => TranscriptBlock::ResearchRun {
                        name: name.to_string(),
                        text,
                    },
                    None => match split_tool_list(&text) {
                        Some(rows) => TranscriptBlock::ToolList(Box::new(
                            tool_list_view.cloned().unwrap_or_else(|| {
                                crate::tool_list_view::ToolTableView::build(&rows)
                            }),
                        )),
                        None => TranscriptBlock::Markdown(text),
                    },
                },
            })
        }
        MessagePart::ToolCall { tool, state, .. } => {
            // A `think` call's lines are its header followed by the thought,
            // which the transcript draws as thinking and opens in full from
            // its `more...` control, so the result preview's cap must not
            // apply: truncating it here would put the rest of the thought out
            // of reach of that control. Every other tool keeps the cap.
            let lines = if canonical_tool_name(tool) == "think" {
                lines()
            } else {
                crate::activity::truncate_result_lines(lines())
            };
            Some(TranscriptBlock::Tool {
                lines,
                status_label: format!("{}: {}", capitalize_tool_name(tool), state.status),
                name: tool.clone(),
                state: match state.status {
                    ToolCallStatus::Pending | ToolCallStatus::Running => ToolState::Running,
                    ToolCallStatus::Completed => ToolState::Done,
                    ToolCallStatus::Error => ToolState::Failed,
                },
                duration_ms: state.duration_ms,
            })
        }
        MessagePart::Reasoning { .. } => {
            let lines = lines();
            (!lines.is_empty()).then_some(TranscriptBlock::Thinking(lines))
        }
        MessagePart::Image(img) => Some(TranscriptBlock::Image {
            name: img
                .path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("image")
                .to_string(),
            path: img.path.clone(),
        }),
    }
}
