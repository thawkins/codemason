//! The message transcript view (the Messages pane).
//!
//! [`MessagesView`] draws `App::session.messages` as blocks: each message is
//! split by [`codemason_app_core::message_blocks::message_to_blocks`], and
//! each block is drawn with its own widget. The assistant's Markdown goes
//! through `egui_commonmark` (headings, lists, tables, links that open in the
//! browser, code blocks with a Copy button); the user's text is plain; tool
//! calls, notices and reasoning are the core's styled lines, laid out with
//! [`crate::styled_text::styled_to_layout_job`]. Every block's text is
//! selectable.
//!
//! # Framing
//!
//! A user turn is a raised card with a `You` chip; an assistant turn has a
//! thin accent rule down its left edge and no frame; a compaction summary is
//! a card with a `Compaction` chip. Turns are separated by the spacing
//! scale's medium gap.
//!
//! # Pending questions
//!
//! A pending question is anchored to the message the `AskUserQuestion` call was
//! made in (app-core stamps [`PendingQuestion::anchor`] on arrival), so its
//! widget is drawn directly after that message and the reply that follows the
//! answer is drawn below the widget rather than above it (spec `userquestion`
//! FR-001, FR-013). Several questions anchored to one message are drawn in
//! arrival order. A question whose anchor message is gone (evicted from a long
//! session) is drawn at the top of the transcript, never at the end. They are
//! not messages: they never enter `message_heights`, are never the quotation
//! under the pointer, and are excluded from the empty state. A question that
//! settles leaves the list and loses its widget on the next frame. A pending
//! question is drawn by [`crate::panels::question_widget::pending_ui`].
//!
//! # Settled records
//!
//! A settled question leaves a record in `SessionView::settled_questions`,
//! carrying the anchor its widget had, and that record is drawn where the
//! widget stood: after the same message, before the widgets still pending
//! there (FR-005, FR-030). Nothing that is still pending can be drawn as a
//! record and nothing that has settled can be drawn as a widget: the two lists
//! are separate, and a record's entry id is distinct from the widget's for the
//! same request, so the record never reuses the widget's measured height. A
//! record is drawn by [`crate::panels::question_widget::settled_ui`].
//!
//! The widget costs only what the focused session's list holds (NFR-001): the
//! entries are built from the slice the caller passes, which is
//! `App::session.questions` (and `App::session.settled_questions` for the
//! records) and never a background session's lists, so a parked session's
//! questions build no entry, lay out nothing and draw nothing here; with
//! nothing pending and no record the entry list is exactly the messages and an
//! idle frame renders none of them again.
//!
//! A widget is an ordinary transcript row, so it is reachable the same way
//! any other off-screen row is (FR-020): the view never scrolls on its own to
//! show it, and [`scroll_to_bottom`] - the prompt's down-arrow button - brings
//! the end of the transcript into view. Nothing here may scroll to a question
//! on its own: that would move a reader who is deliberately reading further up.
//!
//! # Workflow cards
//!
//! What the session's agent handed to the workflow editor, a draft or a proposal, leaves
//! a card in `SessionView::workflow_cards`, drawn by
//! [`crate::panels::workflow_widget::workflow_card_ui`]. It is anchored as a question
//! is: directly after the message that was last when it arrived, in order of arrival,
//! above the questions and plans there, and at the top once that message is gone. It is
//! not a message either, but the welcome of an empty session gives way to it.
//!
//! Unlike a question, a card keeps its entry when it settles: the same card says what
//! became of the draft or the proposal, and has other buttons or none. So it keeps its
//! measured height until it is drawn again, which corrects it. app-core drops the
//! oldest settled cards of a long session. A press is only noted while the transcript is
//! drawn, and done in [`MessagesView::apply_actions`]. A card that
//! arrives never scrolls the view; only a button that the keyboard enters does.
//!
//! # Virtualisation
//!
//! Messages have different heights, so the view cannot use
//! `ScrollArea::show_rows` (uniform rows). It keeps one cached height per
//! message and the cumulative offsets (`offsets[i]` is the top of entry `i`),
//! and draws through `ScrollArea::show_viewport`: a binary search finds
//! the first entry intersecting the viewport, and entries are laid out
//! from there until the viewport's bottom. A message never laid out has an
//! estimated height (its text's line count times the row height). Every entry
//! that is laid out records its real height at the current width, so after
//! a resize the visible messages are corrected on the next frame and the
//! rest as they scroll into view. Only visible entries are ever laid out,
//! so a frame's layout cost does not grow with the transcript.
//!
//! # Cache and streaming
//!
//! Entries are matched to messages by id: when the core evicts the oldest
//! messages, their entries are dropped and every survivor keeps its lines
//! and height; while scrolled up, the scroll offset shrinks by the evicted
//! height so the same message stays in view. While the app is processing,
//! an edited message re-renders at most once per
//! `MESSAGE_STREAM_MIN_INTERVAL` (PERF-042, shared with the terminal), with
//! a repaint scheduled for the end of the window; once processing ends it
//! re-renders at once.
//!
//! Dependencies: `egui`, `egui_commonmark`, `codemason-app-core` (messages,
//! blocks), [`crate::palette`], [`crate::metrics`] and
//! [`crate::styled_text`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use codemason_agent::message::{Message, Role as MessageRole};
use codemason_app_core::activity::{ActivityGroup, group_activity};
use codemason_app_core::app::App;
use codemason_app_core::app::research_review::PendingReview;
use codemason_app_core::app::{
    CardWorkflow, PendingQuestion, PlanDecision, QuestionRequest, SettledPlan, SettledQuestion,
    SettledSpec, SpecImplState, WorkflowCard,
};
use codemason_app_core::markdown::{
    MarkdownPiece, autolink_bare_urls, has_table, split_standalone_images,
};
use codemason_app_core::message_blocks::{ToolState, TranscriptBlock, message_to_blocks_with_view};
use codemason_app_core::message_lines::MESSAGE_STREAM_MIN_INTERVAL;
use codemason_app_core::message_text::canonical_tool_name;
use codemason_app_core::research_progress::ResearchProgress;
use codemason_app_core::styled::{StyledLine, ThemeColor};
use codemason_app_core::tool_list_view::{ToolRow, ToolTableView};
use codemason_app_core::transcript_prefs::{ThinkingDisplay, TranscriptPrefs, Verbosity};
use codemason_types::sanitize_terminal::sanitize_terminal;
use egui::{FontId, Rect, Role, ScrollArea, Sense, WidgetInfo, pos2, vec2};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};

use crate::dialogs::image_view::ImageRef;
use crate::icons::{Icon, icon_label};
use crate::material::chip::{ChipKind, chip_dense_tinted};
use crate::material::feedback::plain_tooltip;
use crate::material::paint_focus_ring;
use crate::material::table::{TableColumn, column_widths, dense_table_row, table_header};
use crate::metrics::{radius, space, text_size};
use crate::palette::Palette;
use crate::panels::code_block::{CodeAction, code_block_ui};
use crate::panels::mermaid::{is_mermaid, mermaid_ui};
use crate::panels::plan_widget;
use crate::panels::question_widget::{self, QuestionAction, QuestionBlock, QuestionChoice};
use crate::panels::research_widget;
use crate::panels::spec_widget;
use crate::panels::workflow_widget::{self, CardAction as WorkflowAction};
use crate::styled_text::{Bold, FONT_SIZE, styled_to_layout_job};
use crate::window_slot::window_slot;

/// How many times wider than egui's noninteractive stroke the border of a
/// markdown table in the transcript is drawn.
pub const TABLE_BORDER_SCALE: f32 = 2.0;

/// The chip on a user turn.
pub const USER_CHIP: &str = "You";

/// The chip on a compaction summary.
pub const COMPACTION_CHIP: &str = "Compaction";

/// Width of the accent rule down an assistant turn's left edge, in points.
const RULE_WIDTH: f32 = 2.0;

/// Width of a card's outline, in points.
const CARD_STROKE: f32 = 1.0;

/// A card's inner margin, top and bottom together.
const CARD_PADDING: f32 = space::SM + space::SM;

/// The largest side of an image thumbnail, in points.
pub const THUMBNAIL_SIZE: f32 = 160.0;

/// The widest an image in a reply is drawn, in points: about a line of
/// reading text.
pub const INLINE_IMAGE_WIDTH: f32 = 640.0;

/// The tallest an image in a reply is drawn, in points.
pub const INLINE_IMAGE_HEIGHT: f32 = 480.0;

/// Width of the caret after a reply that is still streaming, in points.
const CARET_WIDTH: f32 = 7.0;

/// The kicker over a permission card, naming what it is.
const PERMISSION_KICKER: &str = "Permission required";

/// What a permission card says when the window's dialog carries its answers.
const PERMISSION_IN_DIALOG: &str = "Answer it in the permission dialog";

/// What a block asked the caller to do this frame.
#[derive(Debug, Clone, PartialEq, Eq)]
enum BlockAction {
    /// Put this code into the prompt.
    Insert(String),
    /// Show this image at full size.
    Enlarge(ImageRef),
    /// Open the Diff pane on these files, with this one selected.
    OpenDiff(Vec<codemason_app_core::diff_view::FileDiff>, usize),
    /// The reader answered the pending question `request_id` with `response`.
    Answer {
        /// The question the answer belongs to.
        request_id: String,
        /// The option text or typed draft to publish.
        response: String,
    },
    /// The reader dismissed the pending question `request_id`.
    Dismiss {
        /// The question being dismissed.
        request_id: String,
    },
    /// The reader answered the pending permission request `request_id`.
    Permission {
        /// The request the card shows.
        request_id: String,
        /// Once, always or deny.
        decision: codemason_agent::permission::PermissionDecision,
    },
    /// The reader decided the pending plan `decision` this frame.
    Plan(PlanDecision),
    /// The reader pressed a button on the card with this number, of a workflow that an
    /// agent handed over.
    Workflow(u64, WorkflowAction),
    /// The reader pressed a button on a research run's card: Stop (R-20) or
    /// one of the next steps of a stopped run (R-31).
    Research(ResearchCardClick),
}

/// A button pressed on a research run's card, with what app-core needs to act
/// on it without looking the run up again.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ResearchCardClick {
    /// The run's item name.
    name: String,
    /// The run's topic, for a refusal card.
    topic: String,
    /// The command that started the run, which Retry replays.
    invocation: Option<String>,
    /// The file that the finished run names as its result, in the run's folder.
    open: Option<std::path::PathBuf>,
    /// The run's folder.
    folder: Option<std::path::PathBuf>,
    /// The button pressed.
    action: research_widget::CardAction,
}

/// The space between two blocks of one message: the added gap plus the
/// item spacing.
const BLOCK_GAP: f32 = 2.0 * space::XS;

/// The cached `Entry` id of a pending question's block, from its request id.
///
/// The id is stable for as long as the question is pending, so the widget
/// keeps its measured height while other questions arrive or settle around
/// it.
fn question_entry_id(request_id: &str) -> String {
    format!("question::{request_id}")
}

/// The cached `Entry` id of a settled question record's block, from its
/// request id.
///
/// It is a different id from the pending widget's for the same request, so a
/// record is never mistaken for the widget it replaced (FR-030), and it is
/// stable once the record exists, so the record keeps its measured height.
fn settled_question_entry_id(request_id: &str) -> String {
    format!("question-settled::{request_id}")
}

/// The cached `Entry` id of a permission card, from its request id.
///
/// Stable for as long as the request is pending, so the card keeps its measured
/// height while the requests in front of it are answered.
fn permission_entry_id(request_id: &str) -> String {
    format!("permission::{request_id}")
}

/// The cached `Entry` id of a pending plan's block.
///
/// One plan is pending per session at a time, so a constant id is enough: the
/// widget keeps its measured height from frame to frame, and the settled record
/// below takes a different id so the two are never confused.
fn plan_entry_id() -> String {
    "plan-pending".to_string()
}

/// The cached `Entry` id of a settled plan record's block, from its position in
/// the session's settled list.
///
/// The index keeps two records in one session apart; the pending widget's id is
/// different again, so a record is never mistaken for the widget it replaced.
fn settled_plan_entry_id(index: usize) -> String {
    format!("plan-settled::{index}")
}

/// The cached `Entry` id of the card of a workflow, the same in every state: its last
/// height holds until the new one is measured, so nothing jumps.
fn workflow_entry_id(number: u64) -> String {
    format!("workflow-card::{number}")
}

/// The cached `Entry` id of a spec run's progress card.
///
/// One run at a time drives a session, so a constant id is enough: the card
/// keeps its measured height from frame to frame, and the settled record below
/// takes a different id so the two are never confused.
fn spec_entry_id() -> &'static str {
    "spec-running"
}

/// The cached `Entry` id of a settled spec run's record.
///
/// Distinct from the running card's, so a record never reuses the card's
/// measured height, and constant because one slot holds it.
fn settled_spec_entry_id() -> &'static str {
    "spec-settled"
}

/// Accessible label of the transcript.
pub const MESSAGES_LABEL: &str = "Messages";

/// Inner margin, in points, between the transcript's background and text.
const MARGIN: f32 = 4.0;

/// Smallest height change, in points, treated as a real change.
const HEIGHT_EPSILON: f32 = 0.5;

/// Where an entry in the transcript came from.
#[derive(Debug, Clone, PartialEq, Eq)]
enum EntryKind {
    /// A message of the session, drawn in its role's framing.
    Message(MessageRole),
    /// A pending question of the focused session, or the settled record that
    /// replaced one, appended after its messages (spec `userquestion` FR-013,
    /// FR-030).
    ///
    /// Neither is a message: each is drawn as its own card with no turn chip
    /// or accent rule, and neither is part of the model's context (FR-001).
    Question,
    /// A permission request awaiting the person, drawn as its own card where the
    /// request arrived.
    ///
    /// Like a question entry it is drawn as a card with no turn framing, and it
    /// is not part of the model's context. The card answers only the request it
    /// names, so it can never answer a request that is behind the front one.
    Permission,
    /// A plan awaiting the reader's decision, or the settled record that
    /// replaced one.
    ///
    /// Like a question entry it is drawn as its own card with no turn framing,
    /// and it is not part of the model's context: it is a snapshot of what the
    /// agent proposed, drawn where it was proposed.
    Plan,
    /// A `/spec impl` run in progress, or the settled record that replaced one.
    ///
    /// Like a question entry it is drawn as its own card with no turn framing,
    /// and it is not part of the model's context: it reports the run that the
    /// session's own messages already carry.
    Spec,
    /// A draft or a proposal of a workflow that an agent handed over, drawn as a card
    /// of its own, too. It stays when it is decided.
    Workflow,
}

/// One message's (or one pending question's) cached rendering.
struct Entry {
    /// The entry's id, to tell a replaced message from an edited one.
    id: String,
    /// The message's `edit_seq` when `blocks` were made; questions have no
    /// edit sequence and keep `0`.
    edit_seq: u64,
    /// Where the entry came from, which decides its framing.
    kind: EntryKind,
    /// The core's blocks of the message or the question.
    blocks: Vec<TranscriptBlock>,
    /// Whether a pending question's widget may answer it, because its own
    /// answer delay has passed (spec `userquestion` FR-018). `false` for a
    /// message, and for a settled record, which holds no control.
    answerable: bool,
    /// The message's text as written (Markdown for the assistant), for Copy
    /// as Markdown and Quote in reply; terminal escapes removed. Empty for a
    /// question, which is not quoted or copied as message text.
    source: String,
    /// Height in points: the last laid-out height, or an estimate for an
    /// entry never laid out.
    height: f32,
}

impl Entry {
    /// Split `msg` into blocks through the core and estimate its height.
    fn render(msg: &Message, app: &App, rows: RowHeights) -> Self {
        let blocks = group_activity(
            message_to_blocks_with_view(
                msg,
                &app.tool_step_map,
                &app.cwd,
                app.session.tool_list_views.get(&msg.id),
            ),
            app.transcript_prefs.verbosity,
        );
        let mut entry = Self {
            id: msg.id.clone(),
            edit_seq: msg.edit_seq,
            kind: EntryKind::Message(msg.role.clone()),
            blocks,
            answerable: false,
            source: sanitize_terminal(&msg.text_content()).into_owned(),
            height: 0.0,
        };
        entry.height = entry.estimate(rows);
        entry
    }

    /// The entry for one pending question, from the core's block for it.
    ///
    /// # Arguments
    ///
    /// * `request` - the pending question's request.
    /// * `answerable` - whether that question's answer delay has passed, so
    ///   its widget's controls are drawn enabled (FR-018).
    /// * `rows` - the row heights to estimate the entry's height from.
    ///
    /// # Returns
    ///
    /// A question entry whose id is derived from the request id, so the same
    /// question keeps its entry (and its measured height) from frame to
    /// frame.
    fn question(request: &QuestionRequest, answerable: bool, rows: RowHeights) -> Self {
        let mut entry = Self {
            id: question_entry_id(&request.id),
            edit_seq: 0,
            kind: EntryKind::Question,
            blocks: vec![TranscriptBlock::question(request)],
            answerable,
            source: String::new(),
            height: 0.0,
        };
        entry.height = entry.estimate(rows);
        entry
    }

    /// The entry for one settled question record, from the core's block for
    /// it (spec `userquestion` FR-005, FR-030).
    ///
    /// # Arguments
    ///
    /// * `record` - the settled record its session kept.
    /// * `rows` - the row heights to estimate the entry's height from.
    ///
    /// # Returns
    ///
    /// A record entry whose id is derived from the request id and is distinct
    /// from the pending widget's, so the record never reuses the widget's
    /// measured height and the two can never be confused for one another.
    fn settled_question(record: &SettledQuestion, rows: RowHeights) -> Self {
        let mut entry = Self {
            id: settled_question_entry_id(&record.request_id),
            edit_seq: 0,
            kind: EntryKind::Question,
            blocks: vec![TranscriptBlock::question_settled(record)],
            // A settled record holds no control at all, so the gate does not
            // apply to it.
            answerable: false,
            source: String::new(),
            height: 0.0,
        };
        entry.height = entry.estimate(rows);
        entry
    }

    /// The entry for one pending permission request, from the core's block for
    /// it.
    ///
    /// # Arguments
    ///
    /// * `request` - the request, as app-core queued it.
    /// * `answerable` - whether app-core lets a request be answered now: the
    ///   front request, past its answer delay. A card behind the front one is
    ///   drawn with its buttons disabled, so a click cannot answer out of turn.
    /// * `rows` - the row heights to estimate the entry's height from.
    ///
    /// # Returns
    ///
    /// A permission entry whose id comes from the request id, so the card keeps
    /// its measured height from frame to frame.
    fn permission(
        request: &codemason_agent::permission::PermissionRequest,
        answerable: bool,
        rows: RowHeights,
    ) -> Self {
        let mut entry = Self {
            id: permission_entry_id(&request.id),
            edit_seq: 0,
            kind: EntryKind::Permission,
            blocks: vec![TranscriptBlock::permission(request)],
            answerable,
            source: String::new(),
            height: 0.0,
        };
        entry.height = entry.estimate(rows);
        entry
    }

    /// The entry for a plan awaiting the reader's decision, from the core's
    /// block for it.
    ///
    /// # Arguments
    ///
    /// * `text` - the plan text the plan agent wrote.
    /// * `rows` - the row heights to estimate the entry's height from.
    ///
    /// # Returns
    ///
    /// A plan entry with a constant id, so the widget keeps its measured height
    /// from frame to frame.
    fn plan(text: &str, rows: RowHeights) -> Self {
        let mut entry = Self {
            id: plan_entry_id(),
            edit_seq: 0,
            kind: EntryKind::Plan,
            blocks: vec![TranscriptBlock::plan(text)],
            // A plan's buttons are not gated on an answer delay: a plan is not
            // a question, and nothing replaces it that a stray click could
            // decide by mistake.
            answerable: true,
            source: String::new(),
            height: 0.0,
        };
        entry.height = entry.estimate(rows);
        entry
    }

    /// The entry for one settled plan record, from the core's block for it.
    ///
    /// # Arguments
    ///
    /// * `record` - the settled record its session kept.
    /// * `index` - the record's position in the session's settled list, which
    ///   keeps two records in one session apart.
    /// * `rows` - the row heights to estimate the entry's height from.
    ///
    /// # Returns
    ///
    /// A record entry whose id is distinct from the pending widget's, so the
    /// record never reuses the widget's measured height.
    fn settled_plan(record: &SettledPlan, index: usize, rows: RowHeights) -> Self {
        let mut entry = Self {
            id: settled_plan_entry_id(index),
            edit_seq: 0,
            kind: EntryKind::Plan,
            blocks: vec![TranscriptBlock::plan_settled(record.decision)],
            answerable: false,
            source: String::new(),
            height: 0.0,
        };
        entry.height = entry.estimate(rows);
        entry
    }

    /// The entry for a workflow that an agent handed over.
    ///
    /// # Arguments
    ///
    /// * `card` - the line that the session kept.
    /// * `workflow` - how what it is about is open.
    /// * `rows` - the row heights to estimate the entry's height from.
    fn workflow(card: &WorkflowCard, workflow: CardWorkflow, rows: RowHeights) -> Self {
        let mut entry = Self {
            id: workflow_entry_id(card.number),
            edit_seq: 0,
            kind: EntryKind::Workflow,
            blocks: vec![TranscriptBlock::workflow(card, workflow)],
            answerable: false,
            source: String::new(),
            height: 0.0,
        };
        entry.height = entry.estimate(rows);
        entry
    }

    /// The entry for a `/spec impl` run in progress, from the core's block for
    /// it.
    ///
    /// # Arguments
    ///
    /// * `state` - the run's live state.
    /// * `rows` - the row heights to estimate the entry's height from.
    /// * `halted` - whether the session is halted, which the card reports as a
    ///   paused run and which adds its note to the card's height.
    ///
    /// # Returns
    ///
    /// A spec entry with a constant id, so the card keeps its measured height
    /// from frame to frame as its bar and rows move. One run at a time drives a
    /// session, so one id is enough.
    fn spec(state: &SpecImplState, rows: RowHeights, halted: bool) -> Self {
        let mut entry = Self {
            id: spec_entry_id().to_string(),
            edit_seq: 0,
            kind: EntryKind::Spec,
            blocks: vec![TranscriptBlock::spec(state, halted)],
            answerable: false,
            source: String::new(),
            height: 0.0,
        };
        entry.height = entry.estimate(rows);
        entry
    }

    /// The entry for the settled record of a `/spec impl` run.
    ///
    /// # Arguments
    ///
    /// * `record` - the record its session kept.
    /// * `rows` - the row heights to estimate the entry's height from.
    ///
    /// # Returns
    ///
    /// A record entry whose id is distinct from the running card's, so the
    /// record never reuses the card's measured height.
    fn settled_spec(record: &SettledSpec, rows: RowHeights) -> Self {
        let mut entry = Self {
            id: settled_spec_entry_id().to_string(),
            edit_seq: 0,
            kind: EntryKind::Spec,
            blocks: vec![TranscriptBlock::spec_settled(record)],
            answerable: false,
            source: String::new(),
            height: 0.0,
        };
        entry.height = entry.estimate(rows);
        entry
    }

    /// The height this entry is drawn at before it is measured: each block's
    /// text rows, the gaps between blocks, a card's chip and margins, and the
    /// gap after the message. Exact for plain one-paragraph blocks, so a
    /// transcript of short messages settles in one frame.
    fn estimate(&self, rows: RowHeights) -> f32 {
        let text: f32 = self
            .blocks
            .iter()
            .map(|block| {
                let lines = block.plain_text().lines().count().max(1) as f32;
                match block {
                    TranscriptBlock::Markdown(_)
                    | TranscriptBlock::Plain(_)
                    | TranscriptBlock::Image { .. } => lines * rows.label,
                    // One collapsed row; the view keeps the height it measures
                    // once the row is opened.
                    TranscriptBlock::Autofix { .. } => rows.label,
                    TranscriptBlock::QuestionSettled { question, .. } => {
                        settled_card_height(question, rows)
                    }
                    TranscriptBlock::Question {
                        question,
                        options,
                        expire_at_ms,
                        ..
                    } => question_card_height(question, options, expire_at_ms.is_some(), rows),
                    TranscriptBlock::Plan { text } => plan_card_height(text, rows),
                    TranscriptBlock::PlanSettled { .. } => settled_plan_card_height(rows),
                    TranscriptBlock::Workflow { card, workflow } => {
                        workflow_widget::card_height(card.state, *workflow, rows.label)
                    }
                    TranscriptBlock::Spec {
                        spec_id,
                        tasks,
                        current_rank,
                        total,
                        halted,
                    } => spec_widget::card_height(
                        &spec_widget::SpecBlock {
                            spec_id,
                            tasks,
                            current_rank: *current_rank,
                            total: *total,
                            halted: *halted,
                        },
                        rows.label,
                    ),
                    TranscriptBlock::SpecSettled { outcome, .. } => {
                        spec_widget::settled_height(outcome, rows.label)
                    }
                    TranscriptBlock::ResearchRun { .. } => research_card_height(rows),
                    TranscriptBlock::Code { .. } => lines.mul_add(
                        rows.code,
                        rows.header + space::XS + CARD_PADDING + CARD_STROKE,
                    ),
                    TranscriptBlock::ToolList(view) => tool_list_height(view, rows),
                    TranscriptBlock::Permission {
                        permission, detail, ..
                    } => permission_card_height(permission, detail, rows),
                    TranscriptBlock::Notice(_)
                    | TranscriptBlock::Thinking(_)
                    | TranscriptBlock::Tool { .. } => lines * rows.styled,
                    TranscriptBlock::Activity(_) => rows.label,
                    TranscriptBlock::Diff(diff) => {
                        let shown = diff.hunks.first().map_or(0, |h| h.lines.len().min(40)) + 1;
                        (shown as f32).mul_add(rows.code, rows.header + CARD_PADDING + CARD_STROKE)
                    }
                }
            })
            .sum();
        let gaps = self.blocks.len().saturating_sub(1) as f32 * BLOCK_GAP;
        let card = match &self.kind {
            // egui grows a stroked frame by one stroke width in all.
            EntryKind::Message(MessageRole::User | MessageRole::Compaction) => {
                rows.chip + space::XS + CARD_PADDING + CARD_STROKE
            }
            EntryKind::Message(MessageRole::Assistant) => 0.0,
            // A question, a plan, a spec, a workflow or a permission card is
            // drawn as its own card, whose padding its estimate already carries.
            EntryKind::Question
            | EntryKind::Permission
            | EntryKind::Plan
            | EntryKind::Spec
            | EntryKind::Workflow => 0.0,
        };
        text.max(rows.label) + gaps + card + space::MD
    }
}

/// The height of a `/tools list` table block, in points (FR-037): the FR-035
/// summary line, the column heading row, then each section's heading row and
/// its one-line rows.
fn tool_list_height(view: &ToolTableView, rows: RowHeights) -> f32 {
    let tool_rows: usize = view.sections.iter().map(|section| section.rows.len()).sum();
    let lines = (view.sections.len() + tool_rows) as f32;
    lines.mul_add(
        crate::material::table::DENSE_ROW_HEIGHT,
        rows.label + crate::material::table::HEADER_HEIGHT,
    )
}

/// The estimated height of one pending question's card, in points: its
/// padding, the kicker line, the question, the option rows or the answer
/// field, the action row and - for a timed question - its countdown.
///
/// The estimate only has to be close: the card is measured once it is laid
/// out, and the view keeps that height from then on.
///
/// # Arguments
///
/// * `question` - the question text.
/// * `options` - one row per option, empty for a free-text question.
/// * `timed` - whether the question carries a deadline, and so a countdown.
/// * `rows` - the row heights of the current style.
///
/// # Returns
///
/// The height the card is expected to take.
fn question_card_height(question: &str, options: &[String], timed: bool, rows: RowHeights) -> f32 {
    let question_rows = question.lines().count().max(1) as f32;
    let answer_surface = if options.is_empty() {
        crate::material::text_field::HEIGHT
    } else {
        options.len() as f32 * crate::material::list::ONE_LINE_HEIGHT
    };
    let countdown = if timed { space::SM + rows.label } else { 0.0 };
    let head = CARD_PADDING.mul_add(
        2.0,
        rows.label + space::XS + question_rows.mul_add(rows.label, space::MD),
    );
    let body = answer_surface + space::MD + crate::material::button::HEIGHT;
    CARD_STROKE.mul_add(2.0, head + body + countdown)
}

/// The estimated height of one settled question record's card, in points: the
/// card's padding, the kicker line and its outcome badge, the question and the
/// answer line.
///
/// A settled record is non-interactive, so it has no option rows, no answer
/// field and no action row. The estimate only has to be close: the card is
/// measured once it is laid out, and the view keeps that height from then on.
///
/// # Arguments
///
/// * `question` - the question text.
/// * `rows` - the row heights of the current style.
///
/// # Returns
///
/// The height the record is expected to take.
fn settled_card_height(question: &str, rows: RowHeights) -> f32 {
    let question_rows = question.lines().count().max(1) as f32;
    // The kicker row holds the label and its badge side by side, so it is one
    // card-padded row high; the question and the answer line follow it.
    let head = CARD_PADDING.mul_add(
        2.0,
        rows.label + space::XS + question_rows.mul_add(rows.label, space::XS) + rows.label,
    );
    CARD_STROKE.mul_add(2.0, head)
}

/// The estimated height of a permission card, in points: the card's padding,
/// the kicker, the permission and its detail, and the action row.
///
/// The estimate only has to be close: the card is measured once it is laid out,
/// and the view keeps that height from then on.
///
/// # Arguments
///
/// * `permission` - the permission the request is for.
/// * `detail` - the first pattern of the request: what the call will do.
/// * `rows` - the row heights of the current style.
///
/// # Returns
///
/// The height the card is expected to take.
fn permission_card_height(permission: &str, detail: &str, rows: RowHeights) -> f32 {
    let lines = (permission.lines().count() + detail.lines().count()).max(1) as f32;
    let head = CARD_PADDING.mul_add(
        2.0,
        rows.label + space::XS + lines.mul_add(rows.label, space::XS),
    );
    CARD_STROKE.mul_add(2.0, head + space::SM + crate::material::button::HEIGHT)
}

/// The message a permission request arrived after, as app-core recorded it.
///
/// The anchor is the last message of the transcript when the request arrived
/// (app-core stamps it in the request's metadata), so the card is drawn where it
/// was asked rather than after the reply that answers it.
///
/// # Arguments
///
/// * `request` - the request, as app-core queued it.
///
/// # Returns
///
/// The id of the message the card follows, or `None` when the request carried
/// no anchor, which draws the card at the top of the transcript.
fn permission_anchor(request: &codemason_agent::permission::PermissionRequest) -> Option<String> {
    request
        .metadata
        .get("anchor")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

/// Draw a permission request's card: what is asked, and the three answers.
///
/// `Allow` is the filled button and the rightmost of the three, as in the
/// dialog; all three are disabled until app-core lets the request be answered
/// (`App::permission_answerable`), so a card behind the front request, or one
/// that has only just appeared, cannot be answered by a click aimed at it.
///
/// # Arguments
///
/// * `ui` - the block's surface.
/// * `palette` - the colours of the material components.
/// * `permission` - the permission the request is for.
/// * `detail` - the first pattern of the request: what the call will do.
/// * `answerable` - whether the request may be answered now.
/// * `buttons` - whether to draw the three answers; `false` where the permission
///   dialog in this window draws them, and the card only says what is asked.
///
/// # Returns
///
/// The answer the person pressed this frame, if any.
fn permission_card_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    permission: &str,
    detail: &str,
    answerable: bool,
    buttons: bool,
) -> Option<codemason_agent::permission::PermissionDecision> {
    use codemason_agent::permission::PermissionDecision;

    use crate::material::button::{ButtonKind, button};
    use crate::material::card::{CardKind, card_frame};

    let mut chosen = None;
    card_frame(CardKind::Filled, palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(
            egui::RichText::new(PERMISSION_KICKER)
                .color(palette.text)
                .small(),
        );
        ui.label(egui::RichText::new(permission).color(palette.text).strong());
        if !detail.is_empty() {
            ui.add(egui::Label::new(egui::RichText::new(detail).color(palette.text)).wrap());
        }
        if buttons {
            crate::material::dialog::dialog_actions(ui, |ui| {
                ui.add_enabled_ui(answerable, |ui| {
                    if button(
                        ui,
                        palette,
                        ButtonKind::Filled,
                        None,
                        crate::dialogs::permission::ALLOW,
                    )
                    .clicked()
                    {
                        chosen = Some(PermissionDecision::Once);
                    }
                    if button(
                        ui,
                        palette,
                        ButtonKind::Tonal,
                        None,
                        crate::dialogs::permission::ALLOW_ALWAYS,
                    )
                    .clicked()
                    {
                        chosen = Some(PermissionDecision::Always);
                    }
                    if button(
                        ui,
                        palette,
                        ButtonKind::Text,
                        None,
                        crate::dialogs::permission::DENY,
                    )
                    .clicked()
                    {
                        chosen = Some(PermissionDecision::Deny);
                    }
                });
            });
        } else {
            // The dialog in this window offers the three answers, so the card
            // says only what is being asked and where it is answered.
            ui.label(
                egui::RichText::new(PERMISSION_IN_DIALOG)
                    .color(palette.text)
                    .small(),
            );
        }
    });
    chosen
}

/// The estimated height of a pending plan's card, in points: the card's
/// padding, the kicker line, the plan text and the action row.
///
/// The plan wraps, and an estimate cannot know where it breaks, so it counts
/// one row per source line and accepts that the measured height replaces it
/// once the card is laid out.
///
/// # Arguments
///
/// * `text` - the plan text.
/// * `rows` - the row heights of the current style.
///
/// # Returns
///
/// The height the card is expected to take.
fn plan_card_height(text: &str, rows: RowHeights) -> f32 {
    let text_rows = text.lines().count().max(1) as f32;
    let head = CARD_PADDING.mul_add(2.0, rows.label + space::SM);
    let body = text_rows.mul_add(rows.label, space::MD + crate::material::button::HEIGHT);
    CARD_STROKE.mul_add(2.0, head + body)
}

/// The estimated height of a settled plan record's card, in points: the card's
/// padding and its one line naming the decision.
///
/// # Arguments
///
/// * `rows` - the row heights of the current style.
///
/// # Returns
///
/// The height the record is expected to take.
fn settled_plan_card_height(rows: RowHeights) -> f32 {
    CARD_STROKE.mul_add(2.0, CARD_PADDING.mul_add(2.0, rows.label))
}

/// The estimated height of a research run's collapsed card, in points: the
/// card's padding, its header, the progress line, the topic, the phase rail,
/// the activity line, the counts and the disclosure row.
///
/// This is the running card (R-30), which is the tallest it takes: it adds a
/// progress line under its header that a stopped card drops, so the estimate
/// runs one row long once the run ends and the measured height replaces it.
///
/// Its opened log is not modelled, as an opened Auto-fix row's details are
/// not: the estimate only has to be close, because the card is measured once
/// it is laid out and the view keeps that height from then on.
///
/// # Arguments
///
/// * `rows` - the row heights of the current style.
///
/// # Returns
///
/// The height the card is expected to take.
fn research_card_height(rows: RowHeights) -> f32 {
    // The header, the progress line, the topic, the activity and the counts
    // are one row each; the rail is a node and the label beneath it; the
    // disclosure is a dense row.
    let labels = rows.label.mul_add(
        5.0,
        crate::material::stepper::NODE + crate::material::stepper::LABEL_GAP,
    );
    let chrome = CARD_PADDING.mul_add(2.0, crate::material::list::DENSE_HEIGHT);
    // The card spaces its bands by `space::SM`, with a tighter gap either side
    // of the rail.
    let gaps = space::SM.mul_add(5.0, space::XS * 2.0);
    CARD_STROKE.mul_add(2.0, labels + chrome + gaps)
}

/// The row heights a message estimate is built from.
#[derive(Debug, Clone, Copy)]
struct RowHeights {
    /// A row of label text (Markdown, plain text).
    label: f32,
    /// A row of the core's styled lines.
    styled: f32,
    /// The role chip's row.
    chip: f32,
    /// A row of code.
    code: f32,
    /// A code block's header row (its buttons).
    header: f32,
}

impl RowHeights {
    /// The row heights of `ui`'s current style, rounded to whole points as
    /// egui places rows.
    fn of(ui: &egui::Ui) -> Self {
        let body = egui::TextStyle::Body.resolve(ui.style());
        let header = ui.spacing().interact_size.y.round();
        ui.ctx().fonts_mut(|fonts| Self {
            label: fonts.row_height(&body).round(),
            styled: fonts.row_height(&FontId::proportional(FONT_SIZE)).round(),
            chip: fonts
                .row_height(&FontId::proportional(text_size::SMALL))
                .round(),
            code: fonts.row_height(&FontId::monospace(FONT_SIZE)).round(),
            header,
        })
    }
}

/// The virtualised message transcript.
#[derive(Debug)]
pub struct MessagesView {
    /// The transcript's entries in draw order: each message, with the settled
    /// records and pending widgets anchored after it (spec `userquestion`
    /// FR-013, FR-030).
    entries: Vec<Entry>,
    /// `offsets[i]` is the top of entry `i`; the last element is the
    /// total height. Rebuilt when `offsets_dirty`.
    offsets: Vec<f32>,
    /// Whether a height changed since `offsets` was built.
    offsets_dirty: bool,
    /// How many times `offsets` was rebuilt since the view was created.
    offset_rebuilds: usize,
    /// Whether [`Self::entries`] may hold anchored (question or plan) entries:
    /// set when [`Self::place_anchored`] places some, cleared when
    /// [`Self::take_anchored_entries`] lifts them out. While it is clear the
    /// per-frame lift-and-replace has nothing to move and is skipped, so an
    /// idle transcript with no questions or plans costs no rebuild (GU-04).
    has_anchored: bool,
    /// Messages laid out in the last frame.
    laid_out: usize,
    /// Messages rendered through the core since the view was created.
    rendered: usize,
    /// Index of the first message drawn in the last frame.
    first_visible: Option<usize>,
    /// A fixed time to use instead of the system clock (tests).
    clock: Option<Instant>,
    /// When an edited message was last re-rendered (PERF-042 throttle).
    last_stream_render: Option<Instant>,
    /// Whether the last frame ended scrolled to the bottom.
    at_bottom: bool,
    /// The scroll offset at the end of the last frame.
    scroll_offset: f32,
    /// `egui_commonmark`'s cache (parsed images, link hooks).
    markdown: CommonMarkCache,
    /// Code a code block's Insert button asked to put in the prompt, for
    /// the caller to take with [`MessagesView::take_insert`].
    pending_insert: Option<String>,
    /// The index of the message under the pointer in the last frame.
    under_pointer: Option<usize>,
    /// An image a thumbnail click asked to show at full size, for the caller
    /// to take with [`MessagesView::take_enlarge`].
    pending_enlarge: Option<ImageRef>,
    /// The verbosity the entries' blocks were grouped for; a change
    /// regroups every message.
    verbosity: Option<Verbosity>,
    /// Whether a permission card draws the three answers. It does not where the
    /// permission dialog is drawn for the same request in the same window, so
    /// one request never offers two sets of buttons.
    permission_buttons: bool,
    /// The diffs an Open diff button asked the Diff pane to show.
    pending_diff: Option<(Vec<codemason_app_core::diff_view::FileDiff>, usize)>,
    /// A pending question the reader answered or dismissed this frame, for
    /// the caller to take with [`MessagesView::take_question_action`].
    pending_question: Option<crate::panels::question_widget::QuestionAction>,
    /// The permission request a card answered this frame, with the answer it
    /// was given: published through app-core in
    /// [`MessagesView::apply_actions`], which holds the App.
    pending_permission: Option<(String, codemason_agent::permission::PermissionDecision)>,
    /// A pending plan the reader decided this frame, for
    /// [`MessagesView::apply_actions`] to publish through app-core's single
    /// resolution path.
    pending_plan: Option<PlanDecision>,
    /// The button pressed this frame on the card of a workflow with this number.
    pending_workflow: Option<(u64, WorkflowAction)>,
    /// The research card button pressed this frame (R-20, R-31).
    pending_research: Option<ResearchCardClick>,
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Entry")
            .field("id", &self.id)
            .field("edit_seq", &self.edit_seq)
            .field("blocks", &self.blocks.len())
            .field("answerable", &self.answerable)
            .field("source", &self.source.len())
            .field("height", &self.height)
            .finish()
    }
}

/// The messages a [`MessagesView`] shows.
#[derive(Debug, Clone, Copy)]
pub struct MessageSource<'a> {
    /// The messages, oldest first.
    pub messages: &'a [Message],
    /// Whether they are being streamed (the PERF-042 throttle applies).
    pub processing: bool,
    /// The pending questions to draw as inline widgets after the messages, in
    /// arrival order (spec `userquestion` FR-013).
    ///
    /// The caller decides which questions the transcript draws: the focused
    /// session's list in the Messages pane, none in a read-only overlay, so one
    /// question is never drawn on two surfaces at once.
    pub questions: &'a [PendingQuestion],
    /// The settled records to draw after the messages and before the pending
    /// widgets, in the order their questions settled (spec `userquestion`
    /// FR-005, FR-030).
    ///
    /// A record is drawn for a question this session no longer holds as
    /// pending, so nothing that is still pending is ever drawn twice; a record
    /// with no pending entry behind it is the whole transcript footprint that
    /// question leaves. Like `questions`, the caller decides whose records are
    /// drawn: the focused session's in the Messages pane, none in a read-only
    /// overlay.
    pub settled: &'a [SettledQuestion],
    /// The plan awaiting the reader's decision, drawn as an inline widget after
    /// the message it was proposed in; `None` when this session has no plan
    /// pending.
    ///
    /// Like `questions`, the caller decides which transcript draws it: the
    /// Messages pane passes the focused session's plan, a read-only overlay
    /// none, so one plan is never decided from two surfaces at once.
    pub plan: Option<&'a str>,
    /// The plan's transcript anchor: the message the widget is drawn after.
    pub plan_anchor: Option<&'a str>,
    /// The settled plan records to draw after the messages and before the
    /// pending widget, oldest first.
    pub plans_settled: &'a [SettledPlan],
    /// The `/spec impl` run in progress, drawn as a progress card after the
    /// message the run was asked for; `None` when this session has no run.
    ///
    /// Like `plan`, the caller decides which transcript draws it: the Messages
    /// pane passes the focused session's run, a read-only overlay none.
    pub spec: Option<&'a SpecImplState>,
    /// The run's transcript anchor: the message the card is drawn after.
    pub spec_anchor: Option<&'a str>,
    /// The settled record of the last run this session finished or stopped,
    /// drawn where its progress card stood.
    ///
    /// One slot rather than a list, because a session drives one run at a time.
    pub spec_settled: Option<&'a SettledSpec>,
    /// Whether the session is halted (`agent_halted`), so its `/spec impl` run
    /// is paused rather than executing.
    ///
    /// Stop keeps the run's driver so `/resume` can continue it, which leaves
    /// [`Self::spec`] set while nothing runs: without this flag the card would
    /// label the task it stopped at `running` indefinitely.
    pub halted: bool,
    /// The drafts and proposals of workflows that the session's agent handed over,
    /// oldest first.
    pub workflows: &'a [WorkflowCard],
    /// One flag per entry of `questions`, in the same order: whether that
    /// question's answer delay has passed, so its widget may answer it
    /// (spec `userquestion` FR-018).
    ///
    /// A short slice is read as "not answerable yet" for the questions it does
    /// not reach, and an empty slice leaves every widget disabled, which is the
    /// safe direction to fail in: a question drawn before its delay was stamped
    /// cannot be answered from a click aimed at what it replaced.
    pub answerable: &'a [bool],
    /// The pending permission requests to draw as cards, in arrival order: the
    /// focused session's queue.
    ///
    /// Like `questions`, the caller decides which transcript draws them, so a
    /// request is never answerable from two surfaces at once. The queue itself is
    /// passed rather than a slice: it is a `VecDeque`, and its two slices must
    /// not be flattened into an allocation on every frame.
    pub permissions: &'a std::collections::VecDeque<codemason_agent::permission::PermissionRequest>,
    /// Whether app-core lets a permission request be answered now: the front
    /// request, past its answer delay (`App::permission_answerable`). A card
    /// behind the front one is drawn with its buttons disabled.
    pub permission_answerable: bool,
}

/// Where [`MessagesView::show_messages`] moves the view this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ScrollTo {
    /// To the end of the content, which then stays pinned there as content
    /// grows.
    Bottom,
    /// This many points above the end of the content.
    FromBottom(f32),
}

/// Where a [`MessagesView`] drew and how far it is scrolled.
#[derive(Debug, Clone, Copy)]
pub struct ViewScroll {
    /// The rectangle the view filled.
    pub rect: Rect,
    /// The scroll offset from the top, in points.
    pub offset: f32,
    /// The largest scroll offset, in points (zero when everything fits).
    pub max_offset: f32,
    /// The height of one text row, in points.
    pub row_height: f32,
}

/// What [`MessagesView::sync`] changed that drawing must react to.
#[derive(Debug)]
struct SyncOutcome {
    /// Height of the messages evicted from the front of the transcript.
    evicted_height: f32,
    /// When an edit was held back by the streaming throttle, how long until
    /// it may render.
    retry_in: Option<Duration>,
}

impl Default for MessagesView {
    /// An empty view that starts scrolled to the bottom.
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            offsets: Vec::new(),
            offsets_dirty: false,
            offset_rebuilds: 0,
            has_anchored: false,
            laid_out: 0,
            rendered: 0,
            first_visible: None,
            clock: None,
            last_stream_render: None,
            at_bottom: true,
            scroll_offset: 0.0,
            markdown: CommonMarkCache::default(),
            pending_insert: None,
            under_pointer: None,
            pending_enlarge: None,
            verbosity: None,
            permission_buttons: false,
            pending_diff: None,
            pending_question: None,
            pending_permission: None,
            pending_plan: None,
            pending_workflow: None,
            pending_research: None,
        }
    }
}

impl MessagesView {
    /// Draw the transcript of `app` into `ui`, filling the available space.
    ///
    /// The view starts at, and sticks to, the bottom of the transcript
    /// while the user has not scrolled away from it.
    ///
    /// Drawing a pending question is what starts its answer delay, so this
    /// takes the App mutably: the stamp is app-core's, and a widget this call
    /// draws is gated on its own question's delay from the frame it first
    /// appears (spec `userquestion` FR-018).
    ///
    /// # Arguments
    ///
    /// * `ui` - where to draw.
    /// * `app` - the application whose `session.messages` are shown.
    /// * `palette` - the colours of the current theme.
    ///
    /// # Returns
    ///
    /// The transcript's response (hover only), labelled [`MESSAGES_LABEL`].
    pub fn show(&mut self, ui: &mut egui::Ui, app: &mut App, palette: &Palette) -> egui::Response {
        // The focused session's pending questions are drawn after its
        // messages, one widget each (FR-013), so every one of them is stamped
        // as drawn and gated on its own answer delay (FR-018).
        let answerable = app.note_questions_shown();
        // Drawing the transcript shows the front permission request in this
        // window, so its answer delay starts here. The dialog stamps the same
        // request in the main window, and a torn-off session window has no dialog
        // at all: without this its card's buttons would stay disabled for good,
        // in the one view that is meant to answer the request.
        app.note_permission_front();
        // Before drawing, and whatever is on screen: a question that settled
        // off-screen leaves no draft behind (audit GU-02).
        let session = app.session.session_id.as_deref().unwrap_or_default();
        question_widget::reconcile(ui.ctx(), session, &app.session.questions);
        // A torn-off session window raises no permission dialog, so its
        // transcript card is the only place the request can be answered: it
        // keeps its buttons.
        self.show_with_options(ui, app, palette, &app.session.questions, &answerable, true)
    }

    /// Draw the transcript of `app` into `ui` with `questions` as the pending
    /// questions to draw after its messages.
    ///
    /// The caller decides which questions the transcript owns: the Messages
    /// pane passes the focused session's list, a read-only overlay none, so one
    /// question is never drawn - or answered - twice.
    ///
    /// # Arguments
    ///
    /// * `ui` - where to draw.
    /// * `app` - the application whose `session.messages` are shown.
    /// * `palette` - the colours of the current theme.
    /// * `questions` - the pending questions to draw as inline widgets, in
    ///   arrival order; empty to draw none.
    /// * `answerable` - one flag per entry of `questions`, in the same order:
    ///   whether that question's answer delay has passed (FR-018).
    ///
    /// # Returns
    ///
    /// The transcript's response (hover only), labelled [`MESSAGES_LABEL`].
    pub fn show_with_questions(
        &mut self,
        ui: &mut egui::Ui,
        app: &App,
        palette: &Palette,
        questions: &[PendingQuestion],
        answerable: &[bool],
    ) -> egui::Response {
        // The permission dialog is drawn for this session in the same window, so
        // the card says what is asked without repeating its three answers: two
        // "Allow" buttons for one request are two surfaces for one decision.
        self.show_with_options(ui, app, palette, questions, answerable, false)
    }

    /// Draw the transcript with or without a permission card's answers, which is
    /// what [`Self::show_with_questions`] and [`Self::show`] differ on.
    ///
    /// # Arguments
    ///
    /// * `permission_buttons` - whether a permission card draws Allow, Deny and
    ///   Allow always, or only what is asked because the dialog offers them.
    fn show_with_options(
        &mut self,
        ui: &mut egui::Ui,
        app: &App,
        palette: &Palette,
        questions: &[PendingQuestion],
        answerable: &[bool],
        permission_buttons: bool,
    ) -> egui::Response {
        self.permission_buttons = permission_buttons;
        let source = MessageSource {
            messages: &app.session.messages,
            processing: app.session.is_processing,
            questions,
            // Settled records are non-interactive, so the pane always draws
            // them alongside the pending widgets (FR-005, FR-030).
            settled: &app.session.settled_questions,
            // The focused session's plan, drawn where it was proposed. The
            // pending state is read here rather than passed in: unlike a
            // question, a plan carries no per-frame answer delay, so there is
            // nothing for the caller to compute first.
            plan: app
                .session
                .plan_approval_pending
                .as_ref()
                .map(|state| state.plan_text.as_str()),
            plan_anchor: app
                .session
                .plan_approval_pending
                .as_ref()
                .and_then(|state| state.anchor.as_deref()),
            plans_settled: &app.session.settled_plans,
            // The focused session's spec run, drawn where it was asked for. A
            // run carries no per-frame gate, so the state is read here rather
            // than passed in.
            spec: app.session.spec_impl_state.as_ref(),
            spec_anchor: app.session.spec_anchor.as_deref(),
            spec_settled: app.session.spec_settled.as_ref(),
            halted: app.session.agent_halted,
            workflows: &app.session.workflow_cards,
            answerable,
            // The focused session's permission queue, drawn where each request
            // was asked; a card names its own request, so the queue shows whole.
            permissions: &app.session.permission_queue,
            permission_answerable: app.permission_answerable(),
        };
        // The transcript's node is made before its contents, so egui can
        // place every message's widgets under it.
        //
        // Hover only (a click sense would make the transcript a Tab stop);
        // the shell reads a right-click over it from the pointer to open
        // the context menu, as it holds the App mutably.
        let id = ui.scope_id().with("messages_transcript");
        let response = ui.interact(ui.available_rect_before_wrap(), id, Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(Role::Log, true, MESSAGES_LABEL));
        self.show_messages(ui, app, source, palette, None, id);
        response
    }

    /// Draw `source.messages` into `ui`, filling the available space, and
    /// report the scroll geometry.
    ///
    /// # Arguments
    ///
    /// * `ui` - where to draw.
    /// * `app` - the application, for the core's message rendering (tool
    ///   step numbers, display names, working directory).
    /// * `source` - the messages to show and whether they are streaming.
    /// * `palette` - the colours of the current theme.
    /// * `scroll_to` - where to move this frame (a keyboard scroll, or
    ///   keeping a rebuilt view in place); `None` keeps the user's scrolling.
    /// * `node` - the id of the caller's accessibility node for the
    ///   transcript (the `Log` it labels), made before this call; every
    ///   message's widgets are placed under it.
    ///
    /// # Returns
    ///
    /// The drawn rectangle and the scroll offset, largest offset and row
    /// height after this frame.
    pub fn show_messages(
        &mut self,
        ui: &mut egui::Ui,
        app: &App,
        source: MessageSource<'_>,
        palette: &Palette,
        scroll_to: Option<ScrollTo>,
        node: egui::Id,
    ) -> ViewScroll {
        self.laid_out = 0;
        let rows = RowHeights::of(ui);
        let now = self.clock.unwrap_or_else(Instant::now);
        let count = self.entries.len();
        let outcome = self.sync(app, source, rows, now);
        if self.entries.len() != count {
            // A transcript at its end follows in the next frame. Nothing else may ask
            // for one: what is new is below the view, so its height is not measured.
            ui.ctx().request_repaint();
        }
        if let Some(delay) = outcome.retry_in {
            // A streamed edit is waiting out the throttle; draw it then.
            ui.ctx().request_repaint_after(delay);
        }

        let row_height = ui
            .ctx()
            .fonts_mut(|fonts| fonts.row_height(&FontId::proportional(FONT_SIZE)));
        let mut max_offset = 0.0;
        // The prompt's jump-to-the-bottom button raises a request the
        // transcript takes here, on the frame after the click.
        let jump = take_scroll_to_bottom(ui.ctx());
        let research_slot = scroll_to_research_id(ui.ctx());
        let scroll_to = if jump {
            Some(ScrollTo::Bottom)
        } else {
            scroll_to
        };
        let frame = egui::Frame::NONE
            .fill(palette.background)
            .inner_margin(MARGIN)
            .show(ui, |ui| {
                let mut scroll = ScrollArea::vertical()
                    .id_salt("messages_scroll")
                    .auto_shrink(false)
                    .stick_to_bottom(true);
                if let Some(ScrollTo::FromBottom(points)) = scroll_to {
                    // The view fills the space left (`auto_shrink(false)`),
                    // so its largest offset is the content height minus that.
                    if self.offsets_dirty {
                        self.rebuild_offsets();
                    }
                    let total = self.offsets.last().copied().unwrap_or(0.0);
                    let max = (total - ui.available_height()).max(0.0);
                    scroll = scroll.vertical_scroll_offset((max - points).max(0.0));
                } else if let Some(top) = ui
                    .ctx()
                    .data_mut(|d| d.remove_temp::<String>(research_slot))
                    .and_then(|name| self.research_card_top(&name))
                {
                    // The research chip's request (R-39): the run's card at
                    // the top of the view.
                    scroll = scroll.vertical_scroll_offset(top);
                } else if outcome.evicted_height > 0.0 && !self.at_bottom {
                    // Keep the same message at the top of the viewport while
                    // the user is scrolled up: the content above it shrank.
                    scroll = scroll.vertical_scroll_offset(
                        (self.scroll_offset - outcome.evicted_height).max(0.0),
                    );
                }
                let to_bottom = matches!(scroll_to, Some(ScrollTo::Bottom));
                let output = scroll.show_viewport(ui, |ui, viewport| {
                    self.show_visible(
                        ui,
                        viewport,
                        palette,
                        node,
                        source.processing,
                        app.transcript_prefs,
                        // Each pending question's widget state is keyed by
                        // its asking session and request id (FR-003).
                        app.session.session_id.as_deref().unwrap_or_default(),
                        &app.cwd_path,
                        &app.research_progress,
                        &app.research_reviews,
                    );
                    if to_bottom {
                        // Scroll to the end of the content; once there, the
                        // area sticks to the bottom as more arrives.
                        let bottom = ui.max_rect().bottom();
                        ui.scroll_to_rect_animation(
                            Rect::from_min_max(
                                pos2(ui.max_rect().left(), bottom - 1.0),
                                pos2(ui.max_rect().left() + 1.0, bottom),
                            ),
                            Some(egui::Align::BOTTOM),
                            egui::style::ScrollAnimation::none(),
                        );
                    }
                });
                max_offset = (output.content_size.y - output.inner_rect.height()).max(0.0);
                self.scroll_offset = output.state.clamped_offset().y;
                self.at_bottom = self.scroll_offset >= max_offset - HEIGHT_EPSILON;
            });
        ViewScroll {
            rect: frame.response.rect,
            offset: self.scroll_offset,
            max_offset,
            row_height,
        }
    }

    /// The code a code block's Insert button asked for since the last call,
    /// if any. The caller puts it in the prompt (the view only reads the App).
    pub fn take_insert(&mut self) -> Option<String> {
        self.pending_insert.take()
    }

    /// Carry out what the view's blocks asked for this frame: Insert puts
    /// the code at the end of the prompt, on a line of its own, and focuses
    /// it; a thumbnail click opens the image view; Open diff shows the Diff
    /// pane on the message's diffs; a pending question's Answer or Dismiss is
    /// published for the request it was asked in, which settles the widget in
    /// the same frame (spec `userquestion` FR-009, FR-011). Every caller of
    /// [`Self::show_messages`] calls this after it, with the App it may now
    /// change.
    pub fn apply_actions(&mut self, ctx: &egui::Context, app: &mut App) {
        if let Some(code) = self.take_insert() {
            let input = &mut app.session.input;
            if !input.is_empty() && !input.ends_with('\n') {
                input.push('\n');
            }
            input.push_str(&code);
            let end = app.session.input.chars().count();
            // Moves the cursor to the end and refreshes the completion menus.
            app.input_edited(end);
            let prompt = crate::panels::prompt::prompt_id(ctx);
            ctx.memory_mut(|m| m.request_focus(prompt));
        }
        if let Some(image) = self.take_enlarge() {
            crate::dialogs::image_view::open(ctx, image);
        }
        if let Some((files, selected)) = self.pending_diff.take() {
            // Shown in the overlay, not the Diff pane: the pane stays as it
            // was (open or not) and shows the same files if it is open.
            let pane_shown = app.diff_pane.shown;
            app.diff_pane.open(files, selected);
            app.diff_pane.shown = pane_shown;
            crate::dialogs::diff_view::open(ctx);
        }
        if self.route_question_action(app) {
            // The question is settled, so its widget must give way to its
            // record: the entries were built before this frame's answer was
            // known, so draw again now rather than at the next event.
            ctx.request_repaint();
        }
        if let Some((request_id, decision)) = self.pending_permission.take() {
            // app-core refuses a request that is not the front one, so a card
            // for a request behind it answers nothing.
            app.answer_permission_request(&request_id, decision);
            // The answered request left the queue, so the entries built before
            // this frame's answer still hold its card: draw again now.
            ctx.request_repaint();
        }
        if let Some(click) = self.pending_research.take() {
            apply_research_click(ctx, app, click);
            ctx.request_repaint();
        }
        if let Some(decision) = self.pending_plan.take() {
            // The plan is resolved through app-core's single path: it records
            // the decision, restores the agent or dispatches the work, and
            // drops the pending state, so the widget gives way to its record.
            // A `false` answer means there was no plan left to resolve (it was
            // decided elsewhere first), which is a no-op, not an error.
            if app.resolve_plan_pending(decision) {
                ctx.request_repaint();
            }
        }
        if let Some((number, action)) = self.pending_workflow.take() {
            // Only here, for a person's press, is a draft opened or discarded.
            match action {
                WorkflowAction::Show => app.show_workflow_card(number),
                // When it fails, the App's status says why, and the draft still waits.
                WorkflowAction::OpenInWindow => {
                    app.open_workflow_draft(number);
                }
                WorkflowAction::Discard => {
                    app.discard_workflow_draft(number);
                }
            }
            ctx.request_repaint();
        }
    }

    /// Answer or dismiss the pending question the reader chose this frame,
    /// through app-core's single answer path (spec `userquestion` FR-004).
    ///
    /// The choice carries the request id it was made in, so the answer is
    /// published for that request's own session and never for the focused one
    /// (FR-026). Nothing is published twice: a second activation finds the
    /// request already gone from its session's list and app-core declines it
    /// (FR-007), and a request this window no longer holds (answered elsewhere,
    /// or expired) is declined the same way.
    ///
    /// # Arguments
    ///
    /// * `app` - the application that answers the question.
    ///
    /// # Returns
    ///
    /// `true` when the question was settled by this call, `false` when the
    /// reader chose nothing or the request was no longer pending.
    fn route_question_action(&mut self, app: &mut App) -> bool {
        match self.take_question_action() {
            Some(action) => match action.choice {
                QuestionChoice::Answer(response) => {
                    app.answer_question(&action.request_id, response)
                }
                QuestionChoice::Dismiss => app.dismiss_question(&action.request_id),
            },
            None => false,
        }
    }

    /// The image a thumbnail click asked to show at full size since the last
    /// call, if any.
    pub fn take_enlarge(&mut self) -> Option<ImageRef> {
        self.pending_enlarge.take()
    }

    /// The choice the reader made in a pending question's widget since the
    /// last call, if any (spec `userquestion` FR-002).
    ///
    /// The action names the request it belongs to, so the caller answers that
    /// request through app-core's single answer path and never the focused
    /// session (FR-004, FR-026). [`Self::apply_actions`] takes it on the frame
    /// it is made, which is what publishes the answer; this stays available for
    /// a caller that draws the transcript without applying its actions.
    pub fn take_question_action(&mut self) -> Option<QuestionAction> {
        self.pending_question.take()
    }

    /// The text of the message under the pointer in the last frame, if it
    /// has any: its Markdown for an assistant message, as typed for a user's.
    /// A pending question is not a message, so hovering one quotes nothing.
    #[must_use]
    pub fn message_at_pointer(&self) -> Option<&str> {
        self.under_pointer
            .and_then(|i| self.entries.get(i))
            .filter(|e| matches!(e.kind, EntryKind::Message(_)))
            .map(|e| e.source.as_str())
            .filter(|source| !source.trim().is_empty())
    }

    /// How many messages the last frame laid out.
    ///
    /// Counts messages (one layout job each), not wrapped rows; only
    /// messages intersecting the viewport are laid out.
    #[doc(hidden)]
    #[must_use]
    pub fn layout_count(&self) -> usize {
        self.laid_out
    }

    /// How many times the entry offsets were rebuilt since the view was
    /// created (cumulative).
    #[doc(hidden)]
    #[must_use]
    pub fn offset_rebuild_count(&self) -> usize {
        self.offset_rebuilds
    }

    /// How many messages have been rendered through the core since the
    /// view was created (cumulative).
    #[doc(hidden)]
    #[must_use]
    pub fn render_count(&self) -> usize {
        self.rendered
    }

    /// The cached height of each message, in transcript order.
    ///
    /// The question entries anchored among them are not messages and are left
    /// out.
    #[doc(hidden)]
    #[must_use]
    pub fn message_heights(&self) -> Vec<f32> {
        self.message_entries().map(|e| e.height).collect()
    }

    /// How many pending questions the last frame drew a widget for.
    ///
    /// Counts only the pending-widget entries (not the settled records beside
    /// them), so a test can assert one widget per pending question (FR-013)
    /// without reading the accessibility tree.
    #[doc(hidden)]
    #[must_use]
    pub fn question_count(&self) -> usize {
        self.question_entries()
            .filter(|entry| matches!(entry.blocks.first(), Some(TranscriptBlock::Question { .. })))
            .count()
    }

    /// How many permission cards the last frame drew.
    ///
    /// Counts only the cards, so a test can assert one card per queued request
    /// without reading the accessibility tree.
    #[doc(hidden)]
    #[must_use]
    pub fn permission_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| matches!(entry.kind, EntryKind::Permission))
            .count()
    }

    /// Whether each permission card the last frame drew may be answered, in
    /// transcript order: the front request once its delay has passed, and only
    /// it.
    ///
    /// A card behind the front one is drawn with its buttons disabled, so a test
    /// can assert that without reading the accessibility tree.
    #[doc(hidden)]
    #[must_use]
    pub fn permission_answerable_flags(&self) -> Vec<bool> {
        self.entries
            .iter()
            .filter(|entry| matches!(entry.kind, EntryKind::Permission))
            .map(|entry| entry.answerable)
            .collect()
    }

    /// How many settled records the last frame drew (FR-005, FR-030).
    #[doc(hidden)]
    #[must_use]
    pub fn settled_question_count(&self) -> usize {
        self.settled_question_request_ids().len()
    }

    /// The entries drawn for the focused session's plans, in transcript order:
    /// the settled records and the pending widget.
    ///
    /// # Returns
    ///
    /// The plan entries of [`Self::entries`], wherever their anchors place them
    /// among the messages.
    fn plan_entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(|entry| matches!(entry.kind, EntryKind::Plan))
    }

    /// How many plan widgets the last frame drew: `1` while a plan is pending,
    /// `0` otherwise.
    ///
    /// Counts only the pending-widget entries (not the settled records beside
    /// them), so a test can assert the widget gives way to its record without
    /// reading the accessibility tree.
    #[doc(hidden)]
    #[must_use]
    pub fn plan_count(&self) -> usize {
        self.plan_entries()
            .filter(|entry| matches!(entry.blocks.first(), Some(TranscriptBlock::Plan { .. })))
            .count()
    }

    /// How many settled plan records the last frame drew.
    #[doc(hidden)]
    #[must_use]
    pub fn settled_plan_count(&self) -> usize {
        self.plan_entries()
            .filter(|entry| {
                matches!(
                    entry.blocks.first(),
                    Some(TranscriptBlock::PlanSettled { .. })
                )
            })
            .count()
    }

    /// The entries drawn for the focused session's spec run, in transcript
    /// order: the settled record and the running card.
    fn spec_entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(|entry| matches!(entry.kind, EntryKind::Spec))
    }

    /// How many spec progress cards the last frame drew: `1` while a run is
    /// going, `0` otherwise.
    ///
    /// Counts only the running cards, so a test can assert the card gives way
    /// to its record without reading the accessibility tree.
    #[doc(hidden)]
    #[must_use]
    pub fn spec_count(&self) -> usize {
        self.spec_entries()
            .filter(|entry| matches!(entry.blocks.first(), Some(TranscriptBlock::Spec { .. })))
            .count()
    }

    /// How many settled spec records the last frame drew.
    #[doc(hidden)]
    #[must_use]
    pub fn settled_spec_count(&self) -> usize {
        self.spec_entries()
            .filter(|entry| {
                matches!(
                    entry.blocks.first(),
                    Some(TranscriptBlock::SpecSettled { .. })
                )
            })
            .count()
    }

    /// The cached height of each pending question's widget, in transcript
    /// order.
    #[doc(hidden)]
    #[must_use]
    pub fn question_heights(&self) -> Vec<f32> {
        self.question_entries()
            .filter(|entry| matches!(entry.blocks.first(), Some(TranscriptBlock::Question { .. })))
            .map(|e| e.height)
            .collect()
    }

    /// The request ids of the pending questions drawn in the last frame, in
    /// transcript order (FR-013).
    #[doc(hidden)]
    #[must_use]
    pub fn question_request_ids(&self) -> Vec<String> {
        self.question_entries()
            .filter_map(|entry| match entry.blocks.first() {
                Some(TranscriptBlock::Question { request_id, .. }) => Some(request_id.clone()),
                _ => None,
            })
            .collect()
    }

    /// The id of the first message drawn in the last frame.
    #[doc(hidden)]
    #[must_use]
    pub fn first_visible_id(&self) -> Option<&str> {
        self.first_visible
            .and_then(|i| self.entries.get(i))
            .map(|e| e.id.as_str())
    }

    /// Use `now` as the current time instead of the system clock, so the
    /// streaming throttle is deterministic in tests.
    #[doc(hidden)]
    pub fn set_clock(&mut self, now: Instant) {
        self.clock = Some(now);
    }

    /// Bring the cached entries in line with `source.messages`.
    ///
    /// Entries are matched to messages by id, so a message keeps its
    /// rendered lines and measured height when messages before it are
    /// evicted (the core caps a session and drops the oldest message as a
    /// new one arrives). Only new messages and messages whose `edit_seq`
    /// changed are re-rendered through the core; an edited message keeps
    /// its last height until it is measured again, so it does not jump.
    ///
    /// PERF-042: while the app is processing, an edited message that has
    /// already been rendered re-renders at most once per
    /// [`MESSAGE_STREAM_MIN_INTERVAL`]; once processing ends, edits render
    /// at once so the final text is always shown.
    ///
    /// # Returns
    ///
    /// The cumulative height of the messages evicted from the front, and,
    /// when an edit was held back by the throttle, how long until it may
    /// render.
    fn sync(
        &mut self,
        app: &App,
        source: MessageSource<'_>,
        rows: RowHeights,
        now: Instant,
    ) -> SyncOutcome {
        let messages = source.messages;
        let verbosity = app.transcript_prefs.verbosity;
        if self.verbosity.is_some_and(|v| v != verbosity) {
            // The blocks are grouped by verbosity: group every message again.
            self.entries.clear();
            self.offsets_dirty = true;
        }
        self.verbosity = Some(verbosity);
        // The question and plan entries are anchored among the messages and are
        // placed again at the end of this call; take them out now so the
        // message-eviction and reorder steps below see exactly the messages,
        // keeping the measured height each one had last frame.
        let anchored_heights = self.take_anchored_entries();
        let evicted_height = self.drop_evicted_front(messages);
        self.reorder_by_id(messages);

        let throttled = source.processing
            && self
                .last_stream_render
                .is_some_and(|t| now.saturating_duration_since(t) < MESSAGE_STREAM_MIN_INTERVAL);
        let mut held_back = false;
        let mut rendered_edit = false;
        for (i, msg) in messages.iter().enumerate() {
            match self.entries.get_mut(i) {
                Some(entry) if entry.edit_seq == msg.edit_seq => {}
                Some(_) if throttled => held_back = true,
                Some(entry) => {
                    let height = entry.height;
                    *entry = Entry::render(msg, app, rows);
                    entry.height = height;
                    self.rendered += 1;
                    rendered_edit = true;
                    self.offsets_dirty = true;
                }
                None => {
                    self.entries.push(Entry::render(msg, app, rows));
                    self.rendered += 1;
                    self.offsets_dirty = true;
                }
            }
        }
        // The settled records and the pending questions of the focused session
        // are placed after the messages they are anchored to: within one anchor
        // the records come first, in the order their questions settled, then the
        // still-pending widgets in arrival order, so a widget is drawn for each
        // pending question (FR-013) and several queued questions can be answered
        // in any order (FR-022). They are remade every frame from the session's
        // lists, so a question that settles loses its widget and gains its
        // record on the next frame (FR-030).
        self.sync_questions(
            source.questions,
            source.settled,
            source.answerable,
            rows,
            &anchored_heights,
        );
        // A permission request is placed the same way, after the message it
        // arrived after, so it is answered where it was asked rather than in a
        // dialog that hides the transcript it belongs to.
        self.sync_permissions(
            source.permissions,
            source.permission_answerable,
            rows,
            &anchored_heights,
        );
        // The plan entries are placed the same way: the settled records first,
        // then the pending widget, all anchored to the message the plan was
        // proposed in.
        self.sync_plans(source, rows, &anchored_heights);
        // The spec run's card and its settled record are placed the same way,
        // anchored to the message that was last when the run was asked for.
        self.sync_spec(source, rows, &anchored_heights);
        // So are the workflows that the agent handed over.
        self.sync_workflows(app, source.workflows, rows, &anchored_heights);
        if rendered_edit {
            self.last_stream_render = Some(now);
        }
        if self.offsets.len() != self.entries.len() + 1 {
            self.offsets_dirty = true;
        }
        let retry_in = held_back.then(|| {
            let since = self
                .last_stream_render
                .map_or(MESSAGE_STREAM_MIN_INTERVAL, |t| {
                    now.saturating_duration_since(t)
                });
            MESSAGE_STREAM_MIN_INTERVAL.saturating_sub(since)
        });
        SyncOutcome {
            evicted_height,
            retry_in,
        }
    }

    /// Take the anchored entries off [`Self::entries`], leaving the message
    /// entries in transcript order.
    ///
    /// An anchored entry is an entry whose id is not a message's, so the
    /// messages keep their order while the entries anchored among them are
    /// lifted out for [`Self::sync_questions`] and [`Self::sync_plans`] to
    /// place again this frame.
    ///
    /// # Returns
    ///
    /// Each anchored entry's id and last measured height, so the sync methods
    /// can give an entry that is still pending its height back instead of
    /// letting it jump.
    fn take_anchored_entries(&mut self) -> HashMap<String, f32> {
        let mut heights = HashMap::new();
        if !std::mem::take(&mut self.has_anchored) {
            // Nothing is anchored: the entries are already the messages in
            // order, and the offsets still describe them.
            return heights;
        }
        let entries = std::mem::take(&mut self.entries);
        for entry in entries {
            if matches!(
                entry.kind,
                EntryKind::Question
                    | EntryKind::Permission
                    | EntryKind::Plan
                    | EntryKind::Spec
                    | EntryKind::Workflow
            ) {
                heights.insert(entry.id, entry.height);
            } else {
                self.entries.push(entry);
            }
        }
        self.offsets_dirty = true;
        heights
    }

    /// Place the question entries among the message entries, each after the
    /// message it is anchored to.
    ///
    /// The settled records of one anchor come first, in the order their
    /// questions settled, then the pending widgets in arrival order, so several
    /// questions asked at one call all render and any of them can be answered
    /// (FR-013, FR-022). Both are recomputed from their lists every frame,
    /// because each block is a snapshot: the text, options, resolved default
    /// and deadline cannot change while a request is pending, and a record is
    /// final once it exists, but remaking them keeps the transcript in step
    /// with app-core even when a question arrives, settles or is answered
    /// elsewhere. A question that is no longer pending has no widget and its
    /// record is drawn instead (FR-030).
    ///
    /// An entry whose anchor message is not in this transcript - the question
    /// was asked before the transcript was emptied, or the message was evicted
    /// from the front of a long session - goes to the top, where the reader
    /// still meets it, rather than to the end, where it would look like it was
    /// asked after a reply it actually preceded.
    ///
    /// # Arguments
    ///
    /// * `questions` - the focused session's pending questions, in arrival
    ///   order.
    /// * `settled` - the focused session's settled records, oldest first.
    /// * `answerable` - one flag per entry of `questions`, in the same order:
    ///   whether that question's answer delay has passed (FR-018). A question
    ///   past the end of the slice is drawn with its controls disabled.
    /// * `rows` - the row heights to estimate each entry's height from.
    /// * `previous` - each question entry's last measured height, by entry id,
    ///   from [`Self::take_anchored_entries`].
    fn sync_questions(
        &mut self,
        questions: &[PendingQuestion],
        settled: &[SettledQuestion],
        answerable: &[bool],
        rows: RowHeights,
        previous: &HashMap<String, f32>,
    ) {
        if questions.is_empty() && settled.is_empty() {
            return;
        }
        let placed: Vec<(Option<String>, Entry)> = settled
            .iter()
            .map(|record| {
                let mut entry = Entry::settled_question(record, rows);
                if let Some(height) = previous.get(&entry.id) {
                    entry.height = *height;
                }
                (record.anchor.clone(), entry)
            })
            .chain(questions.iter().enumerate().map(|(index, question)| {
                let mut entry = Entry::question(
                    &question.request,
                    answerable.get(index).copied().unwrap_or(false),
                    rows,
                );
                if let Some(height) = previous.get(&entry.id) {
                    entry.height = *height;
                }
                (question.anchor.clone(), entry)
            }))
            .collect();
        self.place_anchored(placed);
    }

    /// Place the permission cards among the message entries, each after the
    /// message the request arrived after.
    ///
    /// The cards are remade every frame from the session's queue, like the
    /// questions: app-core stamps the anchor on arrival, and a card disappears
    /// the moment its request is answered.
    ///
    /// # Arguments
    ///
    /// * `permissions` - the focused session's pending requests, in arrival
    ///   order.
    /// * `answerable` - whether app-core lets a request be answered now.
    /// * `rows` - the row heights to estimate each entry's height from.
    /// * `previous` - each card entry's last measured height, by entry id, from
    ///   [`Self::take_anchored_entries`].
    fn sync_permissions(
        &mut self,
        permissions: &std::collections::VecDeque<codemason_agent::permission::PermissionRequest>,
        answerable: bool,
        rows: RowHeights,
        previous: &HashMap<String, f32>,
    ) {
        if permissions.is_empty() {
            return;
        }
        let placed: Vec<(Option<String>, Entry)> = permissions
            .iter()
            .enumerate()
            .map(|(index, request)| {
                // Only the front request may be answered: app-core refuses every
                // other, and a card whose buttons look live but do nothing is
                // worse than one that says it is waiting its turn.
                let mut entry = Entry::permission(request, answerable && index == 0, rows);
                if let Some(height) = previous.get(&entry.id) {
                    entry.height = *height;
                }
                (permission_anchor(request), entry)
            })
            .collect();
        self.place_anchored(placed);
    }

    /// Place the plan entries among the message entries, each after the message
    /// it was proposed in.
    ///
    /// The settled records of one anchor come first, in the order they settled,
    /// then the pending widget, so a record that replaced the widget is drawn
    /// where the widget was. Both are recomputed from their lists every frame,
    /// for the same reason the questions are: each block is a snapshot, and
    /// remaking them keeps the transcript in step with app-core when a plan is
    /// proposed or decided elsewhere.
    ///
    /// # Arguments
    ///
    /// * `source` - the messages and plan state to draw.
    /// * `rows` - the row heights to estimate each entry's height from.
    /// * `previous` - each plan entry's last measured height, by entry id, from
    ///   [`Self::take_anchored_entries`].
    fn sync_plans(
        &mut self,
        source: MessageSource<'_>,
        rows: RowHeights,
        previous: &HashMap<String, f32>,
    ) {
        if source.plan.is_none() && source.plans_settled.is_empty() {
            return;
        }
        let placed: Vec<(Option<String>, Entry)> = source
            .plans_settled
            .iter()
            .enumerate()
            .map(|(index, record)| {
                let mut entry = Entry::settled_plan(record, index, rows);
                if let Some(height) = previous.get(&entry.id) {
                    entry.height = *height;
                }
                (record.anchor.clone(), entry)
            })
            .chain(source.plan.map(|text| {
                let mut entry = Entry::plan(text, rows);
                if let Some(height) = previous.get(&entry.id) {
                    entry.height = *height;
                }
                (source.plan_anchor.map(str::to_string), entry)
            }))
            .collect();
        self.place_anchored(placed);
    }

    /// Place the spec run's entries among the message entries: its settled
    /// record after the message the run was started at, then - while a run is
    /// going - its progress card.
    ///
    /// Both are recomputed from the session every frame, for the same reason
    /// the questions and plans are: the card is a snapshot of a run whose rank
    /// and task states move, and remaking it keeps the bar in step with
    /// app-core.
    ///
    /// # Arguments
    ///
    /// * `source` - the messages and spec state to draw.
    /// * `rows` - the row heights to estimate each entry's height from.
    /// * `previous` - each spec entry's last measured height, by entry id, from
    ///   [`Self::take_anchored_entries`].
    fn sync_spec(
        &mut self,
        source: MessageSource<'_>,
        rows: RowHeights,
        previous: &HashMap<String, f32>,
    ) {
        if source.spec.is_none() && source.spec_settled.is_none() {
            return;
        }
        let mut placed: Vec<(Option<String>, Entry)> = Vec::new();
        if let Some(record) = source.spec_settled {
            let mut entry = Entry::settled_spec(record, rows);
            if let Some(height) = previous.get(&entry.id) {
                entry.height = *height;
            }
            placed.push((record.anchor.clone(), entry));
        }
        if let Some(state) = source.spec {
            let mut entry = Entry::spec(state, rows, source.halted);
            if let Some(height) = previous.get(&entry.id) {
                entry.height = *height;
            }
            placed.push((source.spec_anchor.map(str::to_string), entry));
        }
        self.place_anchored(placed);
    }

    /// Place the cards of workflows among the message entries, each after the message
    /// that was last when the agent handed it over.
    ///
    /// # Arguments
    ///
    /// * `app` - knows how what a card is about is open.
    /// * `cards` - the session's cards, oldest first.
    /// * `rows` - the row heights to estimate each entry's height from.
    /// * `previous` - each card's last measured height, by entry id, from
    ///   [`Self::take_anchored_entries`].
    fn sync_workflows(
        &mut self,
        app: &App,
        cards: &[WorkflowCard],
        rows: RowHeights,
        previous: &HashMap<String, f32>,
    ) {
        if cards.is_empty() {
            return;
        }
        let entries = cards.iter().map(|card| {
            let workflow = app.card_workflow(card.number);
            let mut entry = Entry::workflow(card, workflow, rows);
            if let Some(height) = previous.get(&entry.id) {
                entry.height = *height;
            }
            (card.anchor.clone(), entry)
        });
        self.place_anchored(entries.collect());
    }

    /// Place `placed` entries among [`Self::entries`], each after the message
    /// it is anchored to.
    ///
    /// Every anchored entry is rebuilt from its list each frame and placed
    /// again, so one anchor's entries keep their list order.
    ///
    /// An entry whose anchor message is not in this transcript - it was built
    /// before the transcript was emptied, or the message was evicted from the
    /// front of a long session - goes to the top, where the reader still meets
    /// it, rather than to the end, where it would look like it was added after
    /// a reply it actually preceded.
    ///
    /// # Arguments
    ///
    /// * `placed` - each entry with the id of the message it follows, or `None`
    ///   to place it at the top.
    fn place_anchored(&mut self, placed: Vec<(Option<String>, Entry)>) {
        // Bucket each entry under its anchor, keeping list order within one
        // anchor. Those without one in this transcript keep it, too: a map of the
        // anchors that are gone would give them another order in each frame.
        let known: HashSet<&str> = self.entries.iter().map(|it| it.id.as_str()).collect();
        let mut by_anchor: HashMap<String, Vec<Entry>> = HashMap::new();
        let mut orphans: Vec<Entry> = Vec::new();
        for (anchor, entry) in placed {
            match anchor.filter(|id| known.contains(id.as_str())) {
                Some(id) => by_anchor.entry(id).or_default().push(entry),
                None => orphans.push(entry),
            }
        }
        // Walk the messages once, placing each anchor's entries after its
        // message. An anchor this transcript no longer holds leaves its entries
        // at the top rather than dropping them, so a question asked before an
        // eviction is still answerable.
        let messages = std::mem::take(&mut self.entries);
        let mut out: Vec<Entry> = Vec::with_capacity(messages.len() + by_anchor.len());
        for message in messages {
            let id = message.id.clone();
            out.push(message);
            if let Some(mut here) = by_anchor.remove(&id) {
                out.append(&mut here);
            }
        }
        orphans.append(&mut out);
        self.entries = orphans;
        self.has_anchored = true;
        self.offsets_dirty = true;
    }

    /// The message entries, in transcript order, without the question entries
    /// anchored among them.
    fn message_entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(|entry| matches!(entry.kind, EntryKind::Message(_)))
    }

    /// The entries drawn for the focused session's questions, in transcript
    /// order: the settled records and the pending widgets.
    ///
    /// # Returns
    ///
    /// The question entries of [`Self::entries`], wherever their anchors place
    /// them among the messages.
    fn question_entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(|entry| matches!(entry.kind, EntryKind::Question))
    }

    /// The request ids of the settled records drawn in the last frame, in
    /// transcript order (FR-005, FR-030).
    #[doc(hidden)]
    #[must_use]
    pub fn settled_question_request_ids(&self) -> Vec<String> {
        self.question_entries()
            .filter_map(|entry| match entry.blocks.first() {
                Some(TranscriptBlock::QuestionSettled { request_id, .. }) => {
                    Some(request_id.clone())
                }
                _ => None,
            })
            .collect()
    }

    /// Drop the entries of messages evicted from the front of `messages`.
    ///
    /// # Returns
    ///
    /// The cumulative height of the dropped entries.
    fn drop_evicted_front(&mut self, messages: &[Message]) -> f32 {
        let Some(first) = messages.first() else {
            return 0.0;
        };
        if self.entries.first().is_none_or(|e| e.id == first.id) {
            return 0.0;
        }
        let Some(count) = self.entries.iter().position(|e| e.id == first.id) else {
            return 0.0;
        };
        self.offsets_dirty = true;
        self.entries.drain(..count).map(|e| e.height).sum()
    }

    /// Put the entries in the order of `messages`, by id.
    ///
    /// Entries already in place are left alone (the usual case, checked
    /// without allocating). Otherwise the entries of the leading messages
    /// that have one are moved into place, the rest are dropped, and
    /// [`Self::sync`] renders the messages after them.
    fn reorder_by_id(&mut self, messages: &[Message]) {
        let in_place = self.entries.len() <= messages.len()
            && self
                .entries
                .iter()
                .zip(messages)
                .all(|(entry, msg)| entry.id == msg.id);
        if in_place {
            return;
        }
        let mut by_id: HashMap<String, Entry> = self
            .entries
            .drain(..)
            .map(|entry| (entry.id.clone(), entry))
            .collect();
        // Entries must stay contiguous from the front; stop at the first
        // message with no entry and let `sync` render the rest.
        self.entries = messages
            .iter()
            .map_while(|msg| by_id.remove(&msg.id))
            .collect();
        self.offsets_dirty = true;
    }

    /// Recompute the cumulative offsets from the entry heights.
    /// Where the newest card of the research run `name` starts, in points
    /// from the top of the content (R-39).
    ///
    /// # Returns
    ///
    /// The card's top, or `None` when no message holds that run's card.
    fn research_card_top(&mut self, name: &str) -> Option<f32> {
        let index = self.entries.iter().rposition(|entry| {
            entry.blocks.iter().any(
                |block| matches!(block, TranscriptBlock::ResearchRun { name: run, .. } if run == name),
            )
        })?;
        if self.offsets_dirty {
            self.rebuild_offsets();
        }
        self.offsets.get(index).copied()
    }

    fn rebuild_offsets(&mut self) {
        self.offsets.clear();
        self.offsets.reserve(self.entries.len() + 1);
        let mut top = 0.0;
        self.offsets.push(top);
        for entry in &self.entries {
            top += entry.height;
            self.offsets.push(top);
        }
        self.offsets_dirty = false;
        self.offset_rebuilds += 1;
    }

    /// Lay out and draw the messages intersecting `viewport`.
    ///
    /// `viewport` is relative to the top of the scrolled content; each
    /// message's widgets are placed under the accessibility node `node`.
    /// While `processing`, the last message, if it is the assistant's, ends
    /// with a caret.
    fn show_visible(
        &mut self,
        ui: &mut egui::Ui,
        viewport: Rect,
        palette: &Palette,
        node: egui::Id,
        processing: bool,
        prefs: TranscriptPrefs,
        session: &str,
        root: &Path,
        research: &[ResearchProgress],
        reviews: &[PendingReview],
    ) {
        let width = ui.available_width().max(1.0);
        if self.offsets_dirty {
            self.rebuild_offsets();
        }
        let total = self.offsets.last().copied().unwrap_or(0.0);
        ui.set_height(total);

        let origin = ui.max_rect().left_top();
        let first = self
            .offsets
            .partition_point(|&top| top <= viewport.min.y)
            .saturating_sub(1);
        let mut y = self.offsets.get(first).copied().unwrap_or(0.0);
        self.first_visible = (first < self.entries.len()).then_some(first);
        let mut height_changed = false;
        let bold = Bold::of(ui.ctx());
        let pointer = ui.input(|i| i.pointer.hover_pos());
        self.under_pointer = None;
        // The caret goes on the reply still streaming, which is the last
        // message - a question anchored after it is not a message and must not
        // take the caret.
        let last = self
            .entries
            .iter()
            .rposition(|entry| matches!(entry.kind, EntryKind::Message(_)))
            .unwrap_or(usize::MAX);
        for (index, entry) in self.entries.iter_mut().enumerate().skip(first) {
            if y >= viewport.max.y {
                break;
            }
            let top = pos2(origin.x, origin.y + y);
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("message", &entry.id))
                    .accessibility_parent(node)
                    .max_rect(Rect::from_min_size(top, vec2(width, f32::INFINITY)))
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            let mut actions = Vec::new();
            let style = BlockStyle {
                palette,
                bold,
                streaming: processing && index == last,
                thinking: prefs.thinking,
                session,
                root,
                research,
                reviews,
                permission_buttons: self.permission_buttons,
            };
            draw_message(&mut child, entry, style, &mut self.markdown, &mut actions);
            for action in actions {
                match action {
                    BlockAction::Insert(code) => self.pending_insert = Some(code),
                    BlockAction::Enlarge(image) => self.pending_enlarge = Some(image),
                    BlockAction::OpenDiff(files, selected) => {
                        self.pending_diff = Some((files, selected));
                    }
                    BlockAction::Answer {
                        request_id,
                        response,
                    } => {
                        self.pending_question = Some(QuestionAction {
                            request_id,
                            choice: QuestionChoice::Answer(response),
                        });
                    }
                    BlockAction::Dismiss { request_id } => {
                        self.pending_question = Some(QuestionAction {
                            request_id,
                            choice: QuestionChoice::Dismiss,
                        });
                    }
                    BlockAction::Permission {
                        request_id,
                        decision,
                    } => self.pending_permission = Some((request_id, decision)),
                    BlockAction::Plan(decision) => self.pending_plan = Some(decision),
                    BlockAction::Workflow(number, action) => {
                        self.pending_workflow = Some((number, action));
                    }
                    BlockAction::Research(click) => self.pending_research = Some(click),
                }
            }
            self.laid_out += 1;

            if pointer.is_some_and(|p| child.min_rect().contains(p) && ui.clip_rect().contains(p)) {
                self.under_pointer = Some(index);
            }
            let height = child.min_rect().height() + space::MD;
            if (entry.height - height).abs() > HEIGHT_EPSILON {
                height_changed = true;
            }
            entry.height = height;
            y += height;
        }
        if height_changed {
            // Positions below the changed message move; draw again with
            // the new offsets.
            self.offsets_dirty = true;
            ui.ctx().request_repaint();
        }
    }
}

/// How a message's blocks are drawn.
#[derive(Clone, Copy)]
struct BlockStyle<'a> {
    /// The active palette.
    palette: &'a Palette,
    /// How bold text is drawn.
    bold: Bold,
    /// Whether the message is the reply still streaming (it ends with a
    /// caret).
    streaming: bool,
    /// How thinking blocks are shown.
    thinking: ThinkingDisplay,
    /// The focused session's id, which keys each pending question's own
    /// widget state (spec `userquestion` FR-003).
    session: &'a str,
    /// The session's folder: relative image paths in replies resolve
    /// against it.
    root: &'a Path,
    /// Every run app-core is tracking, so a research progress message can be
    /// drawn as its card from the live tracker rather than re-parsed from the
    /// log the message holds (see [`crate::panels::research_widget`]).
    research: &'a [ResearchProgress],
    /// The lists that wait to be checked, which the cards of their runs offer.
    reviews: &'a [PendingReview],
    /// Whether a permission card draws its three answers; see
    /// [`MessagesView::show_with_questions`].
    permission_buttons: bool,
}

/// Draw one message: its frame for the role, then its blocks. A pending
/// question is drawn as its own widget with no turn framing (spec
/// `userquestion` FR-001).
fn draw_message(
    ui: &mut egui::Ui,
    entry: &Entry,
    style: BlockStyle<'_>,
    markdown: &mut CommonMarkCache,
    actions: &mut Vec<BlockAction>,
) {
    let palette = style.palette;
    let role = match &entry.kind {
        EntryKind::Message(role) => role,
        // A question, a permission, a plan, a spec run's or a workflow's card is
        // drawn as its own card, with no turn framing: none of them is a message
        // (spec `userquestion` FR-001).
        EntryKind::Question
        | EntryKind::Permission
        | EntryKind::Plan
        | EntryKind::Spec
        | EntryKind::Workflow => {
            ui.set_width(ui.available_width());
            draw_blocks(ui, entry, style, markdown, actions);
            return;
        }
    };
    match role {
        MessageRole::User | MessageRole::Compaction => {
            let chip = if *role == MessageRole::User {
                USER_CHIP
            } else {
                COMPACTION_CHIP
            };
            egui::Frame::NONE
                .fill(palette.raised1)
                .stroke(egui::Stroke::new(CARD_STROKE, palette.border))
                .corner_radius(radius::MD)
                .inner_margin(space::SM)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        egui::RichText::new(chip)
                            .size(text_size::SMALL)
                            .color(palette.muted)
                            .strong(),
                    );
                    draw_blocks(ui, entry, style, markdown, actions);
                });
        }
        MessageRole::Assistant => {
            let response = egui::Frame::NONE
                .inner_margin(egui::Margin {
                    left: (space::MD) as i8,
                    ..egui::Margin::ZERO
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    draw_blocks(ui, entry, style, markdown, actions);
                })
                .response;
            let rect = response.rect;
            ui.painter().rect_filled(
                Rect::from_min_size(rect.left_top(), vec2(RULE_WIDTH, rect.height())),
                0.0,
                palette.accent,
            );
        }
    }
}

/// Draw `entry`'s blocks, top to bottom, separated by the small gap, and
/// collect what their code blocks asked for into `actions`.
fn draw_blocks(
    ui: &mut egui::Ui,
    entry: &Entry,
    style: BlockStyle<'_>,
    markdown: &mut CommonMarkCache,
    actions: &mut Vec<BlockAction>,
) {
    let BlockStyle {
        palette,
        bold,
        streaming,
        thinking,
        session,
        root,
        research,
        reviews,
        permission_buttons,
    } = style;
    ui.spacing_mut().item_spacing.y = space::XS;
    let mut drawn = 0;
    for (index, block) in entry.blocks.iter().enumerate() {
        let hidden_thinking = hides_as_thinking(block);
        if thinking == ThinkingDisplay::Hidden && hidden_thinking {
            continue;
        }
        if drawn > 0 {
            ui.add_space(space::XS);
        }
        drawn += 1;
        let id = window_slot(ui.ctx(), block_id(&entry.id, index));
        match block {
            TranscriptBlock::Markdown(text) => {
                markdown_block_ui(ui, index, text, markdown, root, palette, actions);
            }
            TranscriptBlock::Code { lang, text } if is_mermaid(lang.as_deref()) => {
                let id = ui.scope_id().with(("mermaid", index));
                let outcome = mermaid_ui(ui, id, text, palette, streaming);
                if let Some(image) = outcome.enlarge {
                    actions.push(BlockAction::Enlarge(image));
                }
                if let Some(CodeAction::Insert(code)) = outcome.code {
                    actions.push(BlockAction::Insert(code));
                }
            }
            TranscriptBlock::Code { lang, text } => {
                let id = ui.scope_id().with(("code", index));
                if let Some(CodeAction::Insert(code)) =
                    code_block_ui(ui, id, lang.as_deref(), text, palette)
                {
                    actions.push(BlockAction::Insert(code));
                }
            }
            TranscriptBlock::Plain(text) => {
                ui.add(egui::Label::new(egui::RichText::new(text).color(palette.text)).wrap());
            }
            TranscriptBlock::Autofix { headline, details } => {
                autofix_ui(ui, id, headline, details, palette);
            }
            TranscriptBlock::Notice(lines) => {
                let job = styled_to_layout_job(lines, palette, ui.available_width(), bold);
                ui.add(egui::Label::new(job).wrap());
            }
            TranscriptBlock::ToolList(view) => tool_list_ui(ui, id, view, palette),
            TranscriptBlock::Thinking(lines) => thinking_ui(ui, id, lines, style),
            TranscriptBlock::Diff(diff) => diff_ui(ui, id, entry, diff, palette, actions),
            TranscriptBlock::Activity(group) => activity_ui(ui, id, entry, group, style, actions),
            TranscriptBlock::Question {
                request_id,
                question,
                options,
                default_index,
                expire_at_ms,
                secret,
            } => {
                let block = QuestionBlock {
                    request_id,
                    question,
                    options,
                    default_index: *default_index,
                    expire_at_ms: *expire_at_ms,
                    secret: *secret,
                    // The entry carries this question's own answer-delay
                    // verdict, computed by the caller before the frame was
                    // drawn (FR-018).
                    answerable: entry.answerable,
                };
                pending_question_ui(ui, palette, session, &block, actions);
            }
            // A question that is no longer pending is drawn as its settled
            // record, never as a widget (FR-030).
            TranscriptBlock::QuestionSettled {
                request_id,
                question,
                response,
                outcome,
                secret,
            } => {
                let block = crate::panels::question_widget::SettledQuestionBlock {
                    request_id,
                    question,
                    response,
                    outcome: *outcome,
                    secret: *secret,
                };
                question_widget::settled_ui(ui, palette, &block);
            }
            // A permission request is drawn as its own card, with the three
            // answers as its action row. The answer goes back to app-core by
            // request id, which is what keeps a card from answering another.
            TranscriptBlock::Permission {
                request_id,
                permission,
                detail,
            } => {
                if let Some(decision) = permission_card_ui(
                    ui,
                    palette,
                    permission,
                    detail,
                    entry.answerable,
                    permission_buttons,
                ) {
                    actions.push(BlockAction::Permission {
                        request_id: request_id.clone(),
                        decision,
                    });
                }
            }
            // A plan awaiting review is drawn as its own card, with the four
            // decisions as its action row; the plan body goes through this
            // transcript's own Markdown renderer, so it reads like a reply.
            TranscriptBlock::Plan { text } => {
                let plan = plan_widget::pending_ui(ui, palette, |ui| {
                    markdown_ui(ui, markdown, text, root);
                });
                if let Some(action) = plan {
                    actions.push(BlockAction::Plan(action.decision));
                }
            }
            // A plan that is no longer pending is drawn as its settled record,
            // never as a widget, so it can never be decided twice.
            TranscriptBlock::PlanSettled { decision } => {
                plan_widget::settled_ui(ui, palette, *decision);
            }
            // What an agent handed to the workflow editor. The caller does what is
            // chosen, once the transcript is drawn.
            TranscriptBlock::Workflow { card, workflow } => {
                let action = workflow_widget::workflow_card_ui(ui, palette, card, *workflow);
                if let Some(action) = action {
                    actions.push(BlockAction::Workflow(card.number, action));
                }
            }
            // A spec run in progress is drawn as its own card, whose bar and
            // rows carry its progress. It holds no control: the card reports
            // the run, it does not drive it.
            TranscriptBlock::Spec {
                spec_id,
                tasks,
                current_rank,
                total,
                halted,
            } => {
                spec_widget::running_ui(
                    ui,
                    palette,
                    &spec_widget::SpecBlock {
                        spec_id,
                        tasks,
                        current_rank: *current_rank,
                        total: *total,
                        halted: *halted,
                    },
                );
            }
            // A run that has ended is drawn as its settled record, never as the
            // card it replaced.
            TranscriptBlock::SpecSettled {
                spec_id,
                done,
                total,
                outcome,
            } => {
                spec_widget::settled_ui(
                    ui,
                    palette,
                    &spec_widget::SettledSpecBlock {
                        spec_id,
                        done: *done,
                        total: *total,
                        outcome,
                    },
                );
            }
            // A research run is drawn as its card from the live tracker, so the
            // rail, the counts and the clock are the ones app-core holds. The
            // message's own log is the fallback: a tracker replaced by a new run
            // under the same name leaves the text to draw rather than a card
            // describing a run that is gone.
            //
            // The tracker is matched by name *and* the session that owns it,
            // because the tracker list is app-wide while a message belongs to
            // this session's transcript: a second session starting a run under
            // the same name would otherwise be drawn over this run's saved log.
            TranscriptBlock::ResearchRun { name, text } => {
                match research.iter().find(|progress| {
                    &progress.name == name && progress.session_id.as_deref() == Some(style.session)
                }) {
                    Some(progress) => {
                        let review = reviews.iter().find(|review| {
                            &review.name == name && review.session_id == progress.session_id
                        });
                        if let Some(action) =
                            research_widget::run_ui(ui, palette, progress, review, markdown, root)
                        {
                            // The run's own, whatever the project is by now.
                            let folder = progress.research_root.as_ref();
                            let folder = folder.map(|root| root.join(name));
                            actions.push(BlockAction::Research(ResearchCardClick {
                                name: name.clone(),
                                topic: progress.topic.clone(),
                                invocation: progress.invocation.clone(),
                                open: folder.as_deref().and_then(|f| result_file(progress, f)),
                                folder,
                                action,
                            }));
                        }
                    }
                    None => markdown_ui(ui, markdown, text, root),
                }
            }
            TranscriptBlock::Tool {
                lines,
                status_label,
                state,
                name,
                ..
            } => tool_ui(ui, id, name, lines, status_label, *state, style),
            TranscriptBlock::Image { name, path } => {
                image_block_ui(ui, block, name, path, palette, actions);
            }
        }
    }
    if streaming && matches!(entry.kind, EntryKind::Message(MessageRole::Assistant)) {
        // A caret where the reply will continue.
        let height = ui.text_style_height(&egui::TextStyle::Body);
        let (rect, _) = ui.allocate_exact_size(vec2(CARET_WIDTH, height), Sense::hover());
        ui.painter().rect_filled(rect, 1.0, palette.accent);
    }
}

/// The file that a finished run names as its result, or else the newest report,
/// in the item's `folder`.
fn result_file(
    progress: &codemason_app_core::research_progress::ResearchProgress,
    folder: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let named = progress
        .recipe
        .as_ref()
        .and_then(|recipe| recipe.open.as_ref());
    match named {
        Some(file) => Some(folder.join(file)),
        None => codemason_app_core::app::research_menu::report_path(folder),
    }
}

/// Whether `action` starts something in the window's project. There the name of a
/// run of another project is a different item or none, so its card refuses these.
const fn acts_in_project(action: &research_widget::CardAction) -> bool {
    use research_widget::CardAction;
    match action {
        CardAction::BuildDeck | CardAction::Retry | CardAction::Continue | CardAction::Schedule => {
            true
        }
        CardAction::Stop
        | CardAction::ReviewList
        | CardAction::OpenReport
        | CardAction::OpenComparison
        | CardAction::OpenNewsletter
        | CardAction::OpenFolder
        | CardAction::CopyError(_) => false,
    }
}

/// Carry out a button pressed on a research run's card (R-20, R-31).
///
/// Every action goes through app-core's own entry points - the ones the
/// Research menu and the typed commands use - so a card button and its typed
/// command do the same thing.
fn apply_research_click(ctx: &egui::Context, app: &mut App, click: ResearchCardClick) {
    use crate::dialogs::research_view_tabs::ViewerTab;
    use research_widget::CardAction;
    let ResearchCardClick {
        name,
        topic,
        invocation,
        open,
        folder,
        action,
    } = click;
    let here = app.cwd_path.join("research").join(&name);
    if acts_in_project(&action)
        && (folder.as_ref()).is_some_and(|folder| app.research_refuse_elsewhere(&name, folder))
    {
        return;
    }
    match action {
        CardAction::Stop => {
            app.request_research_cancel(&name);
        }
        CardAction::ReviewList => crate::dialogs::research_review::open(ctx, &name),
        CardAction::OpenReport => open_result(ctx, app, &name, open, ViewerTab::Report),
        CardAction::OpenComparison => open_result(ctx, app, &name, open, ViewerTab::Comparison),
        CardAction::OpenNewsletter => open_result(ctx, app, &name, open, ViewerTab::Updates),
        CardAction::Schedule => crate::dialogs::research_list::open_schedule(ctx, app, &name),
        CardAction::BuildDeck => {
            app.research_run_from_card(&name, &topic, &format!("/research deck {name}"));
        }
        CardAction::Retry => {
            if let Some(line) = invocation {
                app.research_run_from_card(&name, &topic, &line);
            }
        }
        CardAction::Continue => app.research_continue_from_menu(&name, None),
        CardAction::OpenFolder => {
            app.open_folder(&folder.unwrap_or(here));
        }
        CardAction::CopyError(reason) => ctx.copy_text(reason),
    }
}

/// Open the result of a run in the viewer, on `tab`: the file at `path`, or the
/// newest report of item `name`.
fn open_result(
    ctx: &egui::Context,
    app: &mut App,
    name: &str,
    path: Option<std::path::PathBuf>,
    tab: crate::dialogs::research_view_tabs::ViewerTab,
) {
    match &path {
        Some(path) => app.research_open_deck_from_menu(name, path),
        None => app.research_open_from_menu(name),
    }
    crate::dialogs::research_view::open_on(ctx, app, name, path, tab);
}

/// Whether `block` is thinking, which `ThinkingDisplay::Hidden` leaves out:
/// a thinking block, or an activity group that holds only thinking.
fn hides_as_thinking(block: &TranscriptBlock) -> bool {
    match block {
        TranscriptBlock::Thinking(_) => true,
        TranscriptBlock::Activity(group) => thinking_only(group).is_some(),
        TranscriptBlock::Markdown(_)
        | TranscriptBlock::Code { .. }
        | TranscriptBlock::Plain(_)
        | TranscriptBlock::Autofix { .. }
        | TranscriptBlock::Notice(_)
        | TranscriptBlock::ToolList(_)
        | TranscriptBlock::Tool { .. }
        | TranscriptBlock::Image { .. }
        | TranscriptBlock::Diff(_)
        | TranscriptBlock::Question { .. }
        | TranscriptBlock::QuestionSettled { .. }
        | TranscriptBlock::Permission { .. }
        | TranscriptBlock::Plan { .. }
        | TranscriptBlock::PlanSettled { .. }
        | TranscriptBlock::Workflow { .. }
        | TranscriptBlock::Spec { .. }
        | TranscriptBlock::SpecSettled { .. }
        // A run's card is its own surface: it is never thinking, never folded
        // into an activity run, and holds no diff.
        | TranscriptBlock::ResearchRun { .. } => false,
    }
}

/// Draw a markdown block. An image alone in its paragraph is drawn at
/// reading width and clickable; the rest is markdown.
fn markdown_block_ui(
    ui: &mut egui::Ui,
    index: usize,
    text: &str,
    markdown: &mut CommonMarkCache,
    root: &Path,
    palette: &Palette,
    actions: &mut Vec<BlockAction>,
) {
    ui.push_id(index, |ui| {
        // An image alone in its paragraph is drawn here, at
        // reading width and clickable; the rest is markdown.
        for (piece_index, piece) in split_standalone_images(text).iter().enumerate() {
            match piece {
                MarkdownPiece::Markdown(text) => ui.push_id(piece_index, |ui| {
                    markdown_ui(ui, markdown, text, root);
                }),
                MarkdownPiece::Image { alt, src } => ui.push_id(piece_index, |ui| {
                    if let Some(path) = reply_image_ui(ui, alt, src, root, palette) {
                        actions.push(BlockAction::Enlarge(ImageRef::file(&path)));
                    }
                }),
            };
        }
    });
}

/// Draw a pending question's widget and record the answer or dismissal it
/// returns.
fn pending_question_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    session: &str,
    block: &QuestionBlock<'_>,
    actions: &mut Vec<BlockAction>,
) {
    if let Some(question) = question_widget::pending_ui(ui, palette, session, block) {
        actions.push(match question.choice {
            QuestionChoice::Answer(response) => BlockAction::Answer {
                request_id: question.request_id,
                response,
            },
            QuestionChoice::Dismiss => BlockAction::Dismiss {
                request_id: question.request_id,
            },
        });
    }
}

/// Draw an attached image as a clickable thumbnail, or name it when it
/// cannot be loaded.
fn image_block_ui(
    ui: &mut egui::Ui,
    block: &TranscriptBlock,
    name: &str,
    path: &Path,
    palette: &Palette,
    actions: &mut Vec<BlockAction>,
) {
    let size = vec2(THUMBNAIL_SIZE, THUMBNAIL_SIZE);
    if image_ui(ui, path, name, size, ImageFit::Fill) {
        actions.push(BlockAction::Enlarge(ImageRef::file(path)));
    } else if picture_state(ui, path) == crate::image_load::PictureState::Unavailable {
        // A file that cannot be loaded (gone, or a format the
        // window cannot decode) is named instead of drawn. One
        // still on its way is drawn next frame, not named.
        ui.label(egui::RichText::new(block.plain_text()).color(palette.info));
    }
}

/// Draw `text` as markdown, with relative image paths resolved against
/// the session's folder (`root`) rather than the process's, and bare URLs
/// drawn as links.
fn markdown_ui(ui: &mut egui::Ui, cache: &mut CommonMarkCache, text: &str, root: &Path) {
    if has_table(text) {
        // egui_commonmark frames a table in egui's noninteractive stroke;
        // draw it wider here only.
        let border = &mut ui.visuals_mut().widgets.noninteractive.bg_stroke;
        border.width *= TABLE_BORDER_SCALE;
    }
    CommonMarkViewer::new()
        .default_implicit_uri_scheme(crate::image_load::file_uri_dir(root))
        .show(ui, cache, &autolink_bare_urls(text));
}

/// Draw a whole document as markdown, as the transcript draws a reply's.
///
/// This is the transcript's own renderer for a surface outside the transcript
/// that shows a document of its own - the research viewer, which shows an
/// item's `RESEARCH.md`. Everything the transcript does applies unchanged, so a
/// report reads here as it reads in a reply: a table's border is drawn wider,
/// a relative image path resolves against `root` (the document's own folder)
/// and a bare URL is drawn as a link.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `cache` - the renderer's cache; a caller keeps it between frames.
/// * `text` - the document, as markdown.
/// * `root` - the folder a relative path in it is read from.
pub fn markdown_document(ui: &mut egui::Ui, cache: &mut CommonMarkCache, text: &str, root: &Path) {
    markdown_ui(ui, cache, text, root);
}

/// A document made ready to draw once, rather than on every frame (R-25).
///
/// [`markdown_document`] scans the text for a table and copies it to turn bare
/// URLs into links each time it draws; for a long report repainted many times
/// a second that is the bulk of the frame. The viewer prepares the report once
/// and draws it section by section, so only the sections in view are laid out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreparedDocument {
    /// The document's top-level sections, bare URLs already linked; each
    /// starts at a `#` or `##` heading, except a preamble before the first.
    pub sections: Vec<String>,
    /// Whether the document has a table, whose border is drawn wider.
    pub has_table: bool,
}

/// How many documents [`prepare_document`] has prepared in this process,
/// for tests that check a viewer prepares its report once.
static DOCUMENT_PREPARATIONS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// The number of documents prepared so far (see [`prepare_document`]).
#[doc(hidden)]
#[must_use]
pub fn document_preparations() -> usize {
    DOCUMENT_PREPARATIONS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Prepare `text` for drawing with [`markdown_section`]: link its bare URLs,
/// note whether it has a table, and split it at its top-level headings.
///
/// The headings are found by parsing, so a `#` line inside a code block of
/// any fence length is never a split point. Each section is drawn on its own,
/// so the document's reference definitions (`[d]: https://...`) are appended
/// to every section, where they render as nothing, so a `[docs][d]` link
/// resolves whichever section defines it.
#[must_use]
pub fn prepare_document(text: &str) -> PreparedDocument {
    use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag};

    DOCUMENT_PREPARATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let linked = autolink_bare_urls(text);
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    let definitions: Vec<&str> = Parser::new_ext(&linked, options)
        .reference_definitions()
        .iter()
        .filter_map(|(_, def)| linked.get(def.span.clone()))
        .map(str::trim)
        .collect();
    let mut starts = vec![0];
    let mut depth = 0usize;
    for (event, range) in Parser::new_ext(&linked, options).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                let top_heading = matches!(
                    tag,
                    Tag::Heading {
                        level: HeadingLevel::H1 | HeadingLevel::H2,
                        ..
                    }
                );
                if depth == 0 && top_heading && range.start > 0 {
                    starts.push(range.start);
                }
                depth += 1;
            }
            Event::End(_) => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    starts.push(linked.len());
    let sections = starts
        .windows(2)
        .filter_map(|bounds| linked.get(bounds[0]..bounds[1]))
        .filter(|section| !section.trim().is_empty())
        .map(|section| {
            let mut section = section.to_string();
            if !definitions.is_empty() {
                section.push_str("\n\n");
                section.push_str(&definitions.join("\n"));
            }
            section
        })
        .collect();
    PreparedDocument {
        sections,
        has_table: has_table(text),
    }
}

/// Draw one section of a [`PreparedDocument`], as [`markdown_document`]
/// draws a whole document.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `cache` - the renderer's cache; a caller keeps it between frames.
/// * `section` - the section's markdown, its bare URLs already linked.
/// * `has_table` - whether the document has a table (its border is widened).
/// * `root` - the folder a relative path in it is read from.
pub fn markdown_section(
    ui: &mut egui::Ui,
    cache: &mut CommonMarkCache,
    section: &str,
    has_table: bool,
    root: &Path,
) {
    if has_table {
        let border = &mut ui.visuals_mut().widgets.noninteractive.bg_stroke;
        border.width *= TABLE_BORDER_SCALE;
    }
    CommonMarkViewer::new()
        .default_implicit_uri_scheme(crate::image_load::file_uri_dir(root))
        .show(ui, cache, section);
}

/// Where an image in a reply is read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplyImageSource {
    /// A file: an absolute path, a path relative to the session's folder,
    /// or a `file://` URL.
    File(PathBuf),
    /// A web (or other non-file) URL, which the window does not load: it
    /// would tell that server the reply was read.
    NotLoaded,
}

/// Resolve an image source written in a reply.
///
/// # Arguments
///
/// * `src` - the source as written in `![alt](src)`.
/// * `root` - the session's folder, for relative paths.
///
/// # Returns
///
/// The file to read, or [`ReplyImageSource::NotLoaded`] for a URL of any
/// scheme but `file`.
#[must_use]
pub fn reply_image_source(src: &str, root: &Path) -> ReplyImageSource {
    if let Some(path) = crate::image_load::uri_path(src) {
        return ReplyImageSource::File(path);
    }
    if src.contains("://") || src.starts_with("data:") {
        return ReplyImageSource::NotLoaded;
    }
    let path = Path::new(src);
    ReplyImageSource::File(if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    })
}

/// What state the image file at `path`'s decode is in this frame.
fn picture_state(ui: &egui::Ui, path: &Path) -> crate::image_load::PictureState {
    crate::image_load::picture_state(ui.ctx(), &crate::image_load::file_uri(path))
}

/// How an image is fitted into its box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImageFit {
    /// Fill the box, keeping the image's shape (a thumbnail).
    Fill,
    /// Keep the image's own size, scaling down only to fit the box.
    Shrink,
}

/// Draw the image file at `path` within `max_size`, clickable, with `name`
/// as its accessible text and tooltip; nothing when it cannot be loaded.
///
/// # Returns
///
/// `true` when it was clicked.
fn image_ui(
    ui: &mut egui::Ui,
    path: &Path,
    name: &str,
    max_size: egui::Vec2,
    fit: ImageFit,
) -> bool {
    if picture_state(ui, path) != crate::image_load::PictureState::Ready {
        return false;
    }
    let image = egui::Image::new(crate::image_load::file_uri(path));
    let image = match fit {
        ImageFit::Fill => image,
        ImageFit::Shrink => image.fit_to_original_size(1.0),
    };
    let image = image
        .max_size(max_size)
        .corner_radius(radius::SM)
        .alt_text(format!("Image: {name}"))
        .sense(Sense::CLICK);
    ui.add(image).on_hover_text(name).clicked()
}

/// Draw an image that stood alone in a reply's paragraph, at reading width
/// (at most [`INLINE_IMAGE_WIDTH`] by [`INLINE_IMAGE_HEIGHT`]); one that
/// cannot be shown is named, with why.
///
/// # Returns
///
/// The image's file when it was clicked, to show at full size.
fn reply_image_ui(
    ui: &mut egui::Ui,
    alt: &str,
    src: &str,
    root: &Path,
    palette: &Palette,
) -> Option<PathBuf> {
    let name = if alt.is_empty() { src } else { alt };
    let note = |ui: &mut egui::Ui, why: &str| {
        ui.label(egui::RichText::new(format!("[image: {name}] {why}")).color(palette.info));
    };
    match reply_image_source(src, root) {
        ReplyImageSource::NotLoaded => {
            note(ui, "(web images are not loaded)");
            None
        }
        ReplyImageSource::File(path) => {
            let size = vec2(
                ui.available_width().min(INLINE_IMAGE_WIDTH),
                INLINE_IMAGE_HEIGHT,
            );
            if image_ui(ui, &path, name, size, ImageFit::Shrink) {
                Some(path)
            } else {
                // Only a decode that can never finish is reported: one still
                // in flight is drawn next frame, not called broken.
                if picture_state(ui, &path) == crate::image_load::PictureState::Unavailable {
                    note(ui, "(cannot be shown)");
                }
                None
            }
        }
    }
}

/// The id of a message's block, for state kept across frames (whether a
/// row is open): stable while the message streams and as the view scrolls.
#[must_use]
pub fn block_id(message_id: &str, block_index: usize) -> egui::Id {
    egui::Id::unique(("transcript_block", message_id, block_index))
}

/// The label of a running activity row's spinner.
pub const ACTIVITY_RUNNING_LABEL: &str = "Running";

/// The header of a collapsed thinking block.
pub const THINKING_LABEL: &str = "Thinking";

/// The accessible label of the control that collapses every open block.
pub const COLLAPSE_ALL_LABEL: &str = "Collapse all expanded blocks";

/// The accessible label of the control that jumps to the end of the
/// transcript.
pub const SCROLL_TO_BOTTOM_LABEL: &str = "Scroll to the bottom of the transcript";

/// egui id of the pending jump-to-the-bottom request.
fn scroll_to_bottom_id(ctx: &egui::Context) -> egui::Id {
    window_slot(ctx, egui::Id::unique("transcript_scroll_to_bottom"))
}

/// Move the transcript to its end, so the last line sits at the bottom of the
/// window, and keep it there as more arrives.
///
/// The caller that raises the request is the prompt's own button, which holds
/// no [`MessagesView`]; the next [`MessagesView::show_messages`] takes it, so
/// a request made after the transcript was drawn this frame lands on the next.
///
/// # Arguments
///
/// * `ctx` - the context whose memory holds the request.
pub fn scroll_to_bottom(ctx: &egui::Context) {
    let slot = scroll_to_bottom_id(ctx);
    ctx.data_mut(|d| d.insert_temp(slot, true));
    // The prompt is drawn after the transcript, so the request this frame is
    // taken by the next one: ask for it.
    ctx.request_repaint();
}

/// egui id of a pending request to show a research run's card.
fn scroll_to_research_id(ctx: &egui::Context) -> egui::Id {
    window_slot(ctx, egui::Id::unique("transcript_scroll_to_research"))
}

/// Scroll the transcript to the card of the research run `name` (R-39): the
/// status bar's research chip raises this after focusing the run's session,
/// and the next [`MessagesView::show_messages`] takes it.
///
/// # Arguments
///
/// * `ctx` - the context whose memory holds the request.
/// * `name` - the run's item name.
pub fn scroll_to_research(ctx: &egui::Context, name: &str) {
    let slot = scroll_to_research_id(ctx);
    ctx.data_mut(|d| d.insert_temp(slot, name.to_string()));
    ctx.request_repaint();
}

/// Take a pending jump-to-the-bottom request, if one was raised since the last
/// call.
fn take_scroll_to_bottom(ctx: &egui::Context) -> bool {
    let slot = scroll_to_bottom_id(ctx);
    ctx.data_mut(|d| d.remove_temp::<bool>(slot))
        .unwrap_or(false)
}

/// Whether the transcript was asked to go somewhere and has not been drawn since.
///
/// # Arguments
///
/// * `ctx` - the context whose memory holds the request.
///
/// # Returns
///
/// `true` until the next [`MessagesView::show_messages`].
#[must_use]
pub fn is_scroll_requested(ctx: &egui::Context) -> bool {
    let (bottom, research) = (scroll_to_bottom_id(ctx), scroll_to_research_id(ctx));
    ctx.data(|d| d.get_temp::<bool>(bottom).is_some() || d.get_temp::<String>(research).is_some())
}

/// Forget where the transcript was asked to go, when it is not drawn.
///
/// # Arguments
///
/// * `ctx` - the context whose memory holds the request.
pub(crate) fn drop_scroll_requests(ctx: &egui::Context) {
    let (bottom, research) = (scroll_to_bottom_id(ctx), scroll_to_research_id(ctx));
    ctx.data_mut(|d| {
        d.remove::<bool>(bottom);
        d.remove::<String>(research);
    });
}

/// egui id of the collapse epoch: a counter [`collapse_all`] bumps, which
/// closes every disclosure row that has not been opened since.
fn collapse_epoch_id(ctx: &egui::Context) -> egui::Id {
    window_slot(ctx, egui::Id::unique("transcript_collapse_epoch"))
}

/// The current collapse epoch (0 before anything has been collapsed).
fn collapse_epoch(ctx: &egui::Context) -> u64 {
    let slot = collapse_epoch_id(ctx);
    ctx.data(|d| d.get_temp(slot)).unwrap_or(0)
}

/// Close every disclosure row in the transcript: the activity rows, the
/// thinking rows, and any other block that opens.
///
/// A row keeps its open flag with the epoch it was opened in, so bumping the
/// epoch closes every row at once and a row opened afterwards stays open.
/// Rows that are scrolled out of view close too: their flag is not read
/// until they are laid out, and then the epoch has moved on.
///
/// # Arguments
///
/// * `ctx` - the context whose memory holds the epoch.
pub fn collapse_all(ctx: &egui::Context) {
    let next = collapse_epoch(ctx) + 1;
    let slot = collapse_epoch_id(ctx);
    ctx.data_mut(|d| d.insert_temp(slot, next));
}

/// A tool call's lines, labelled with its status for assistive technology.
/// A `think` call's thought is drawn as thinking. A finished call's leading
/// marker (`* ` or `[x] `) is drawn as a check or
/// a cross icon beside the lines instead.
#[allow(clippy::too_many_arguments)]
fn tool_ui(
    ui: &mut egui::Ui,
    id: egui::Id,
    name: &str,
    lines: &[StyledLine],
    status_label: &str,
    state: ToolState,
    style: BlockStyle<'_>,
) {
    // A `think` call's reasoning follows the thinking display, like the
    // model's own reasoning: its header is the call, the lines under it the
    // thought.
    if canonical_tool_name(name) == "think" && lines.len() > 1 {
        tool_ui(ui, id, "", &lines[..1], status_label, state, style);
        thinking_ui(ui, id.with("thought"), &lines[1..], style);
        return;
    }
    let icon = match state {
        ToolState::Done => Some((Icon::Check, style.palette.success)),
        ToolState::Failed => Some((Icon::Cross, style.palette.error)),
        ToolState::Running => None,
    };
    let mut lines = lines.to_vec();
    let marked = lines
        .first()
        .and_then(|l| l.spans.first())
        .is_some_and(|marker| matches!(marker.text.as_str(), "* " | "[x] "));
    let Some((icon, color)) = icon.filter(|_| marked) else {
        draw_tool_lines(ui, &lines, status_label, style);
        return;
    };
    if let Some(first) = lines.first_mut() {
        first.spans.remove(0);
    }
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = space::XS;
        ui.label(icon_label(ui.ctx(), icon, FONT_SIZE, color));
        draw_tool_lines(ui, &lines, status_label, style);
    });
}

/// A tool call's lines as one selectable label.
fn draw_tool_lines(
    ui: &mut egui::Ui,
    lines: &[StyledLine],
    status_label: &str,
    style: BlockStyle<'_>,
) {
    let job = styled_to_layout_job(lines, style.palette, ui.available_width(), style.bold);
    let text = job.text.clone();
    let response = ui.add(egui::Label::new(job).wrap());
    response
        .widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{text}\n{status_label}")));
}

/// The open state of the row at `id`: the user's choice, if they made one,
/// or `default_open` until they do.
///
/// The choice is kept with the collapse epoch it was last settled in.
/// [`collapse_all`] bumps the epoch, so a row settled in an earlier epoch is
/// closed here and its choice becomes "closed"; a row first drawn after the
/// collapse takes `default_open` as before, so a reply streaming later still
/// opens while it streams. The row is settled in the current epoch either
/// way, so the next `collapse_all` closes it.
fn row_open(ui: &mut egui::Ui, id: egui::Id, default_open: bool) -> bool {
    let epoch = collapse_epoch(ui.ctx());
    let key = id.with("open");
    let (mut chosen, settled) = ui
        .data(|d| d.get_temp::<(Option<bool>, u64)>(key))
        .unwrap_or((None, epoch));
    let collapsed = settled < epoch;
    if collapsed {
        chosen = Some(false);
    }
    let settled_now = (chosen, epoch);
    if ui.data(|d| d.get_temp::<(Option<bool>, u64)>(key)) != Some(settled_now) {
        ui.data_mut(|d| d.insert_temp(key, settled_now));
    }
    chosen.unwrap_or(default_open)
}

/// Record `chosen` as the user's choice for the row at `id`, settled in the
/// current collapse epoch.
fn set_row_open(ui: &mut egui::Ui, id: egui::Id, chosen: Option<bool>) {
    let epoch = collapse_epoch(ui.ctx());
    ui.data_mut(|d| d.insert_temp(id.with("open"), (chosen, epoch)));
}

/// A row that opens and closes the content under it: a disclosure triangle
/// and `label`, as one click-only button that reports whether it is
/// expanded. `extra` draws after the label on the same row. Whether it is
/// open is kept under `id`; until it is first clicked it is `default_open`.
///
/// # Returns
///
/// Whether the content is open.
fn disclosure(
    ui: &mut egui::Ui,
    id: egui::Id,
    label: &str,
    icon: Option<Icon>,
    palette: &Palette,
    default_open: bool,
    extra: impl FnOnce(&mut egui::Ui),
) -> bool {
    let mut open = row_open(ui, id, default_open);
    let mut clicked = false;
    ui.horizontal(|ui| {
        if let Some(icon) = icon {
            let size = egui::TextStyle::Body.resolve(ui.style()).size;
            ui.label(icon_label(ui.ctx(), icon, size, palette.muted));
        }
        let row = ui.text_style_height(&egui::TextStyle::Body);
        let galley = egui::WidgetText::from(egui::RichText::new(label).color(palette.muted))
            .into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Body,
            );
        let size = vec2(row + space::XS + galley.size().x, row.max(galley.size().y));
        let (rect, response) = ui.allocate_exact_size(size, Sense::CLICK);
        clicked |= response.clicked();
        if ui.is_rect_visible(rect) {
            // A triangle pointing right when closed, down when open.
            let icon = Rect::from_center_size(
                pos2(rect.left() + row / 2.0, rect.center().y),
                vec2(row * 0.5, row * 0.5),
            );
            let points = if open {
                vec![icon.left_top(), icon.right_top(), icon.center_bottom()]
            } else {
                vec![icon.left_top(), icon.right_center(), icon.left_bottom()]
            };
            ui.painter().add(egui::Shape::convex_polygon(
                points,
                palette.muted,
                egui::Stroke::NONE,
            ));
            let text_pos = pos2(
                rect.left() + row + space::XS,
                rect.center().y - galley.size().y / 2.0,
            );
            ui.painter().galley(text_pos, galley, palette.muted);
        }
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
        ui.ctx()
            .accesskit_node_builder(response.id, |node| node.set_expanded(open));
        extra(ui);
    });
    if clicked {
        open = !open;
        set_row_open(ui, id, Some(open));
        // The row's own open flag changed under it, so the content below it
        // is redrawn now rather than on the next frame.
        ui.ctx().request_repaint();
    }
    open
}

/// The most lines of a thought a collapsed block shows before a
/// [`THINKING_MORE_LABEL`] control.
pub const THINKING_PREVIEW_LINES: usize = 5;

/// The control under a thought cut short at [`THINKING_PREVIEW_LINES`], which
/// shows the whole thought.
pub const THINKING_MORE_LABEL: &str = "more...";

/// The count shown to the right of a thinking row, e.g. "12 lines".
#[must_use]
pub fn thinking_lines_label(count: usize) -> String {
    if count == 1 {
        "1 line".to_string()
    } else {
        format!("{count} lines")
    }
}

/// The columns of the `/tools list` table (spec `metatoolspec` FR-034): the
/// tool's name, its status, its source and the FR-038 one-line summary.
const TOOL_LIST_COLUMNS: [TableColumn<'static>; 4] = [
    TableColumn {
        label: "Tool",
        share: 1.3,
        min_width: 120.0,
        sortable: false,
    },
    TableColumn {
        label: "Status",
        share: 0.8,
        min_width: 92.0,
        sortable: false,
    },
    TableColumn {
        label: "Source",
        share: 0.9,
        min_width: 80.0,
        sortable: false,
    },
    TableColumn {
        label: "Summary",
        share: 3.0,
        min_width: 160.0,
        sortable: false,
    },
];

/// Draw a `/tools list` report as a Material table (FR-037).
///
/// The FR-035 summary line opens the block; the column headings are drawn
/// once, then each bundle section is headed (`git - 19 tools`) with one
/// one-line row per tool: the name, a Material chip carrying the status word
/// in the status colour, the source and the FR-038 summary cell.
///
/// Only the rows that intersect the viewport are laid out (NFR-005): a row
/// above or below it just advances the cursor, so a 159-row table costs the
/// rows in view and no more.
///
/// A row's full description is reachable without leaving the transcript: it
/// is the row's hover tooltip, and a click on the row opens it in place.
/// Each row's accessible name is `<tool>: <status>`.
fn tool_list_ui(ui: &mut egui::Ui, id: egui::Id, view: &ToolTableView, palette: &Palette) {
    ui.add(egui::Label::new(egui::RichText::new(view.summary_line()).color(palette.muted)).wrap());
    let widths = column_widths(&TOOL_LIST_COLUMNS, ui.available_width());
    let width = crate::material::table::table_width(&widths);
    let _ = table_header(ui, palette, &TOOL_LIST_COLUMNS, &widths, None); // INTENTIONAL: no column is sortable, so no heading click is ever reported
    let clip = ui.clip_rect();
    let row_height = crate::material::table::DENSE_ROW_HEIGHT;
    for section in &view.sections {
        let mut y = ui.cursor().top();
        if y + row_height > clip.top() && y < clip.bottom() {
            tool_list_heading_ui(ui, &section.heading(), width, palette);
        } else {
            ui.add_space(row_height);
        }
        for row in &section.rows {
            y = ui.cursor().top();
            let row_id = id.with(("tool", row.name.as_str()));
            let open = row_open(ui, row_id, false);
            let extra = if open {
                tool_list_description_height(ui, &row.description)
            } else {
                0.0
            };
            if y + row_height + extra > clip.top() && y < clip.bottom() {
                tool_list_row_ui(ui, id, row, &widths, palette);
                if open {
                    ui.add(
                        egui::Label::new(egui::RichText::new(&row.description).color(palette.text))
                            .wrap(),
                    );
                }
            } else {
                ui.add_space(row_height + extra);
            }
        }
    }
}

/// Draw one section heading line of the `/tools list` table (`git - 19 tools`)
/// in one row's height, so every line of the virtualised table shares the one
/// height.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `heading` - the section's heading, `<bundle> - <n> tools`.
/// * `width` - the table's width, in points.
/// * `palette` - the colours.
fn tool_list_heading_ui(ui: &mut egui::Ui, heading: &str, width: f32, palette: &Palette) {
    let (rect, _) = ui.allocate_exact_size(
        vec2(width, crate::material::table::DENSE_ROW_HEIGHT),
        Sense::hover(),
    );
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    row.add(egui::Label::new(
        egui::RichText::new(heading).strong().color(palette.text),
    ));
}

/// The height an expanded row's full description takes, wrapped to the ui's
/// width: measured before the row is laid out, so the rows under it keep
/// their places and a row outside the viewport can be skipped by its height.
///
/// # Arguments
///
/// * `ui` - the ui the description would be drawn in.
/// * `description` - the tool's full description.
///
/// # Returns
///
/// The description's wrapped height plus the gap above it, in points.
fn tool_list_description_height(ui: &egui::Ui, description: &str) -> f32 {
    let width = ui.available_width().max(1.0);
    let galley = ui.painter().layout(
        description.to_string(),
        egui::FontId::proportional(text_size::BODY),
        ui.visuals().text_color(),
        width,
    );
    galley.size().y + space::XS
}

/// Draw one row of the `/tools list` table: its four cells, its accessible
/// name `<tool>: <status>`, its hover tooltip, and the click that opens its
/// full description under the row.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `id` - the block's id, which salts the row's own state.
/// * `row` - the tool's row.
/// * `widths` - the columns' widths, from [`column_widths`].
/// * `palette` - the colours.
fn tool_list_row_ui(
    ui: &mut egui::Ui,
    id: egui::Id,
    row: &ToolRow,
    widths: &[f32],
    palette: &Palette,
) {
    let row_id = id.with(("tool", row.name.as_str()));
    let open = row_open(ui, row_id, false);
    let response = dense_table_row(ui, palette, widths, false, |cell_ui, column| match column {
        0 => tool_list_cell(cell_ui, &row.name, palette.text),
        1 => {
            let colour = palette.color(row.status.theme_color().unwrap_or(ThemeColor::Text));
            chip_dense_tinted(
                cell_ui,
                palette,
                ChipKind::Assist,
                None,
                row.status.label(),
                colour,
            );
        }
        2 => tool_list_cell(cell_ui, &row.source, palette.muted),
        _ => tool_list_cell(cell_ui, &row.summary, palette.text),
    });
    let name = row.name.as_str();
    let status_word = row.status.label();
    let response = response.interact(Sense::click());
    response.widget_info(move || {
        WidgetInfo::labeled(Role::Label, true, format!("{name}: {status_word}"))
    });
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_expanded(open));
    let response = plain_tooltip(response, palette, &row.description);
    if response.clicked() {
        set_row_open(ui, row_id, Some(!open));
        ui.ctx().request_repaint();
    }
}

/// Draw one text cell of the `/tools list` table: one line, elided at the
/// cell's edge rather than wrapping or widening the column (FR-038).
fn tool_list_cell(ui: &mut egui::Ui, text: &str, colour: egui::Color32) {
    ui.add(egui::Label::new(egui::RichText::new(text).color(colour)).truncate());
}

/// A thinking block, as [`ThinkingDisplay`] asks: hidden, in full, or under a
/// "Thinking" row that shows the thought's line count.
///
/// A collapsed thought always shows its first [`THINKING_PREVIEW_LINES`] lines
/// in place; one with more lines ends in a [`THINKING_MORE_LABEL`] control that
/// opens the whole thought in place. Collapsing the row again (on it, or with
/// [`collapse_all`]) returns the block to that preview. A thought of up to
/// [`THINKING_PREVIEW_LINES`] lines starts open, so it is never cut short.
fn thinking_ui(ui: &mut egui::Ui, id: egui::Id, lines: &[StyledLine], style: BlockStyle<'_>) {
    let draw = |ui: &mut egui::Ui, shown: &[StyledLine]| {
        let job = styled_to_layout_job(shown, style.palette, ui.available_width(), style.bold);
        ui.add(egui::Label::new(job).wrap());
    };
    let cut = lines.len() > THINKING_PREVIEW_LINES;
    let preview = &lines[..lines.len().min(THINKING_PREVIEW_LINES)];
    match style.thinking {
        ThinkingDisplay::Hidden => {}
        // Expanded shows every line at once, so there is nothing to cut.
        ThinkingDisplay::Expanded => draw(ui, lines),
        ThinkingDisplay::Collapsed => {
            let count = thinking_lines_label(lines.len());
            let open = disclosure(ui, id, THINKING_LABEL, None, style.palette, !cut, |ui| {
                ui.label(egui::RichText::new(count).color(style.palette.muted));
            });
            draw(ui, if open { lines } else { preview });
            if cut && !open && more_control(ui, id, style.palette) {
                set_row_open(ui, id, Some(true));
                ui.ctx().request_repaint();
            }
        }
    }
}

/// Draw the [`THINKING_MORE_LABEL`] control that opens the thought under the
/// preview at `id`.
///
/// # Returns
///
/// Whether it was clicked.
fn more_control(ui: &mut egui::Ui, id: egui::Id, palette: &Palette) -> bool {
    let row = ui.text_style_height(&egui::TextStyle::Body);
    let galley =
        egui::WidgetText::from(egui::RichText::new(THINKING_MORE_LABEL).color(palette.link))
            .into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Body,
            );
    ui.push_id(id.with("more"), |ui| {
        let (rect, response) =
            ui.allocate_exact_size(galley.size().max(vec2(row, row)), Sense::CLICK);
        if ui.is_rect_visible(rect) {
            ui.painter().galley(rect.left_top(), galley, palette.link);
        }
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, THINKING_MORE_LABEL));
        ui.ctx()
            .accesskit_node_builder(response.id, |node| node.set_expanded(false));
        response.clicked()
    })
    .inner
}

/// An Auto-fix wake-up: one row - the prompt's first line, cut at the row's
/// edge, with a disclosure chevron at its end - that opens to the rest of the
/// prompt as plain wrapped text.
///
/// The row is a control: a click opens and closes it, and so do `Enter` and
/// `Space` while `Tab` has given it the focus (drawn with the Material focus
/// ring). It keeps its open flag under `id` through
/// [`row_open`]/[`set_row_open`], so [`collapse_all`] closes it like every other
/// disclosure. It starts collapsed: wake-ups arrive repeatedly and the
/// transcript has to stay scannable.
///
/// The accessible name is the whole headline even when the drawn text is
/// truncated, so assistive technology reads the wake-up in full.
fn autofix_ui(ui: &mut egui::Ui, id: egui::Id, headline: &str, details: &str, palette: &Palette) {
    let mut open = row_open(ui, id, false);
    let icon_size = egui::TextStyle::Body.resolve(ui.style()).size;
    let chevron = icon_label(
        ui.ctx(),
        if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        },
        icon_size,
        palette.muted,
    );
    let chevron = egui::WidgetText::from(chevron).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Body,
    );
    let width = ui.available_width();
    let text_width = (width - chevron.size().x - space::XS).max(0.0);
    let galley = egui::WidgetText::from(egui::RichText::new(headline).color(palette.text))
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            text_width,
            egui::TextStyle::Body,
        );
    // Whether the row cuts the headline, read before the galley is painted (the
    // painter takes it by value).
    let elided = galley.elided;
    let row = ui.text_style_height(&egui::TextStyle::Body);
    let height = row.max(galley.size().y).max(chevron.size().y);
    // `Sense::click()` rather than `Sense::CLICK`: the row is a control, so
    // `Tab` reaches it and `Enter` or `Space` on it opens it exactly as a click
    // does. The pane records it so that the same `Enter` opens this row rather
    // than also sending the prompt's draft.
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    crate::panels::keyboard_owner::register(ui.ctx(), response.id);
    if ui.is_rect_visible(rect) {
        ui.painter().galley(
            pos2(rect.left(), rect.center().y - galley.size().y / 2.0),
            galley,
            palette.text,
        );
        ui.painter().galley(
            pos2(
                rect.right() - chevron.size().x,
                rect.center().y - chevron.size().y / 2.0,
            ),
            chevron,
            palette.muted,
        );
        paint_focus_ring(ui, &response, egui::CornerRadius::same(radius::XS), palette);
    }
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), headline));
    // The row paints its own galley, so `egui` has no elided tooltip for it: a
    // headline cut at the row's edge is given back whole on the hover, which is
    // the only way a reader with a pointer sees what was cut.
    let response = if elided {
        plain_tooltip(response, palette, headline)
    } else {
        response
    };
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_expanded(open));
    if response.clicked() {
        open = !open;
        set_row_open(ui, id, Some(open));
        // The row's own open flag changed under it, so the text below it is
        // drawn now rather than on the next frame.
        ui.ctx().request_repaint();
    }
    if open {
        ui.add(egui::Label::new(egui::RichText::new(details).color(palette.text)).wrap());
    }
}

/// An activity row: its summary, a spinner while a call runs and the
/// failure count in the error colour; opened, every folded block.
fn activity_ui(
    ui: &mut egui::Ui,
    id: egui::Id,
    entry: &Entry,
    group: &ActivityGroup,
    style: BlockStyle<'_>,
    actions: &mut Vec<BlockAction>,
) {
    // A group of reasoning only is drawn as its thinking blocks, so the
    // thinking display alone decides whether and how it shows.
    if let Some(thoughts) = thinking_only(group) {
        for (index, lines) in thoughts.into_iter().enumerate() {
            thinking_ui(ui, id.with(index), lines, style);
        }
        return;
    }
    let palette = style.palette;
    let label = group.summary.label();
    let errors = group.summary.errors;
    let summary = group.summary;
    let kind = if summary.edits > 0 {
        Icon::Edit
    } else if summary.commands > 0 {
        Icon::Command
    } else if summary.searches > 0 {
        Icon::Search
    } else if summary.reads > 0 {
        Icon::Read
    } else if summary.other > 0 {
        Icon::Agent
    } else {
        Icon::Info
    };
    let open = disclosure(ui, id, &label, Some(kind), palette, false, |ui| {
        if group.running {
            crate::panels::status_bar::busy_spinner(ui, palette, ACTIVITY_RUNNING_LABEL);
        }
        if errors > 0 {
            ui.label(egui::RichText::new(format!("{errors} failed")).color(palette.error));
        }
    });
    if !open {
        return;
    }
    egui::Frame::NONE
        .inner_margin(egui::Margin {
            left: space::LG as i8,
            ..egui::Margin::ZERO
        })
        .show(ui, |ui| {
            for (index, item) in group.items.iter().enumerate() {
                match item {
                    TranscriptBlock::Tool {
                        lines,
                        status_label,
                        state,
                        name,
                        ..
                    } => tool_ui(ui, id.with(index), name, lines, status_label, *state, style),
                    TranscriptBlock::Thinking(lines) => {
                        thinking_ui(ui, id.with(index), lines, style);
                    }
                    TranscriptBlock::Markdown(_)
                    | TranscriptBlock::Code { .. }
                    | TranscriptBlock::Plain(_)
                    | TranscriptBlock::Autofix { .. }
                    | TranscriptBlock::Notice(_)
                    | TranscriptBlock::ToolList(_)
                    | TranscriptBlock::Image { .. }
                    | TranscriptBlock::Activity(_)
                    // Never folded into a group (`activity::folds`), so a
                    // group cannot hold one.
                    | TranscriptBlock::Question { .. }
                    | TranscriptBlock::QuestionSettled { .. }
                    | TranscriptBlock::Permission { .. }
                    | TranscriptBlock::Plan { .. }
                    | TranscriptBlock::PlanSettled { .. }
                    | TranscriptBlock::Workflow { .. }
                    | TranscriptBlock::Spec { .. }
                    | TranscriptBlock::SpecSettled { .. }
                    | TranscriptBlock::ResearchRun { .. } => {}
                TranscriptBlock::Diff(diff) => {
                    diff_ui(ui, id.with(index), entry, diff, palette, actions);
                    }
                }
            }
        });
}

/// Every diff of `entry`, in order, folded ones included.
fn entry_diffs(entry: &Entry) -> Vec<&codemason_app_core::diff_view::FileDiff> {
    let mut diffs = Vec::new();
    for block in &entry.blocks {
        match block {
            TranscriptBlock::Diff(diff) => diffs.push(diff),
            TranscriptBlock::Activity(group) => {
                diffs.extend(group.items.iter().filter_map(|item| match item {
                    TranscriptBlock::Diff(diff) => Some(diff),
                    TranscriptBlock::Markdown(_)
                    | TranscriptBlock::Code { .. }
                    | TranscriptBlock::Plain(_)
                    | TranscriptBlock::Autofix { .. }
                    | TranscriptBlock::Notice(_)
                    | TranscriptBlock::ToolList(_)
                    | TranscriptBlock::Tool { .. }
                    | TranscriptBlock::Thinking(_)
                    | TranscriptBlock::Image { .. }
                    | TranscriptBlock::Activity(_)
                    | TranscriptBlock::Question { .. }
                    | TranscriptBlock::QuestionSettled { .. }
                    | TranscriptBlock::Permission { .. }
                    | TranscriptBlock::Plan { .. }
                    | TranscriptBlock::PlanSettled { .. }
                    | TranscriptBlock::Workflow { .. }
                    | TranscriptBlock::Spec { .. }
                    | TranscriptBlock::SpecSettled { .. }
                    | TranscriptBlock::ResearchRun { .. } => None,
                }));
            }
            TranscriptBlock::Markdown(_)
            | TranscriptBlock::Code { .. }
            | TranscriptBlock::Plain(_)
            | TranscriptBlock::Autofix { .. }
            | TranscriptBlock::Notice(_)
            | TranscriptBlock::ToolList(_)
            | TranscriptBlock::Tool { .. }
            | TranscriptBlock::Thinking(_)
            | TranscriptBlock::Image { .. }
            | TranscriptBlock::Question { .. }
            | TranscriptBlock::QuestionSettled { .. }
            | TranscriptBlock::Permission { .. }
            | TranscriptBlock::Plan { .. }
            | TranscriptBlock::PlanSettled { .. }
            | TranscriptBlock::Workflow { .. }
            | TranscriptBlock::Spec { .. }
            | TranscriptBlock::SpecSettled { .. }
            | TranscriptBlock::ResearchRun { .. } => {}
        }
    }
    diffs
}

/// An inline diff; Open diff asks for the Diff pane on the message's diffs
/// with this one selected.
///
/// The card is drawn in its own id scope: two calls that change the same
/// file give two cards on one path, and the card's scroll area is salted
/// with the path alone, so without a scope per card the second would reuse
/// the first's id and egui would paint its ID-clash warning ("First use of
/// ScrollArea ID ..." / "Second use of ...") over both.
fn diff_ui(
    ui: &mut egui::Ui,
    id: egui::Id,
    entry: &Entry,
    diff: &codemason_app_core::diff_view::FileDiff,
    palette: &Palette,
    actions: &mut Vec<BlockAction>,
) {
    let opened = ui.push_id(id, |ui| {
        crate::panels::diff::inline_diff_ui(ui, diff, palette)
    });
    if opened.inner {
        let diffs = entry_diffs(entry);
        let selected = diffs
            .iter()
            .position(|d| std::ptr::eq(*d, diff))
            .unwrap_or(0);
        let files = diffs.into_iter().cloned().collect();
        actions.push(BlockAction::OpenDiff(files, selected));
    }
}

/// The thinking blocks of `group` when it holds nothing else.
fn thinking_only(group: &ActivityGroup) -> Option<Vec<&[StyledLine]>> {
    group
        .items
        .iter()
        .map(|item| match item {
            TranscriptBlock::Thinking(lines) => Some(lines.as_slice()),
            TranscriptBlock::Markdown(_)
            | TranscriptBlock::Code { .. }
            | TranscriptBlock::Plain(_)
            | TranscriptBlock::Autofix { .. }
            | TranscriptBlock::Notice(_)
            | TranscriptBlock::ToolList(_)
            | TranscriptBlock::Tool { .. }
            | TranscriptBlock::Image { .. }
            | TranscriptBlock::Activity(_)
            | TranscriptBlock::Diff(_)
            | TranscriptBlock::Question { .. }
            | TranscriptBlock::QuestionSettled { .. }
            | TranscriptBlock::Permission { .. }
            | TranscriptBlock::Plan { .. }
            | TranscriptBlock::PlanSettled { .. }
            | TranscriptBlock::Workflow { .. }
            | TranscriptBlock::Spec { .. }
            | TranscriptBlock::SpecSettled { .. }
            | TranscriptBlock::ResearchRun { .. } => None,
        })
        .collect()
}
