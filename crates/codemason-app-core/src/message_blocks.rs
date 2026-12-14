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
//! Every text a block carries is passed through `sanitize_terminal` first
//! (SEC-080), as the line renderer does.
//!
//! Depends on `codemason-types` (messages, `sanitize_terminal`),
//! `pulldown-cmark` (finding code blocks) and [`crate::message_lines`]
//! (tool-call and notice lines). The question and plan blocks read
//! [`crate::app::QuestionRequest`], [`crate::app::SettledQuestion`] and
//! [`crate::app::PlanDecision`]; `app` does not depend on this module, so the
//! reference is one-way.

use std::collections::HashMap;
use std::hash::BuildHasher;
use std::path::PathBuf;

use codemason_agent::message::{Message, MessagePart, Role, ToolCallStatus};
use codemason_types::sanitize_terminal::sanitize_terminal;

use crate::message_lines::part_lines;
use crate::message_text::{canonical_tool_name, capitalize_tool_name, is_agent_notice};
use crate::styled::StyledLine;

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
    /// An agent notice, as styled lines.
    Notice(Vec<StyledLine>),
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
    /// An attached image.
    Image {
        /// The file name shown for it.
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
    /// one source of truth; [`part_block`] keeps the message text beside it so
    /// a frontend that no longer holds the run has the log to fall back on.
    ResearchRun {
        /// The run's name, as the message's first line spells it.
        name: String,
        /// The message verbatim: the log the card stands in for.
        text: String,
    },
}

/// Where one task of a spec run stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
#[derive(Debug, Clone, PartialEq, Eq)]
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
            Self::Plan { text } => text.clone(),
            Self::PlanSettled { decision } => {
                format!("Plan decided: {}", decision.label())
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
    msg.parts
        .iter()
        .flat_map(|part| {
            let block = part_block(&msg.role, part, tool_step_map, cwd);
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
            block
                .into_iter()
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
                    None => TranscriptBlock::Markdown(text),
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
