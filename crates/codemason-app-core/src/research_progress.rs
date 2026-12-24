//! Research progress tracking for the `/research create` slash command.
//!
//! The TUI's `crate::app::TuiResearchObserver` forwards
//! [`codemason_research::SessionEvent`]s from the research engine to the TUI via
//! [`Event::AgentNotice`]. Each event carries a structured payload (prefixed with
//! [`PROGRESS_SENTINEL`]) that this module parses into [`ResearchStep`] entries
//! accumulated on a [`ResearchProgress`] tracker.
//!
//! The TUI renders the tracker as a single, self-updating log list in the
//! message window so users can follow each research phase (setup, web, local,
//! specs, synthesize, assemble, finalize) and its progress instead of a stream
//! of raw JSON lines.
//!
//! [`Event::AgentNotice`]: codemason_types::event::Event::AgentNotice

use std::time::{Duration, Instant};

pub use codemason_research::session::SessionPhase;

pub use codemason_research::Depth;
use codemason_research::recipe::RecipeEvent;
pub use codemason_research::recipe::{ResearchKind, StageState};
use codemason_research::session::{AnalysisEvent, SessionEvent, SynthesisEvent, SynthesizeOutcome};
use codemason_types::strutil::truncate_chars;

use crate::app::research_review_edit::{plain_text, without_hidden};
use crate::app::sanitize_for_display;
use crate::deck_progress::DeckTracker;
/// Sentinel prefix marking an [`Event::AgentNotice`] message as a research
/// progress update. The remainder of the message is a JSON payload produced by
/// [`encode_progress_event`].
///
/// Using a sentinel (instead of a new `Event` variant) keeps the change local
/// to the TUI and avoids touching the shared `codemason-types` event enum and its
/// SSE serializer.
///
/// [`Event::AgentNotice`]: codemason_types::event::Event::AgentNotice
pub const PROGRESS_SENTINEL: &str = "__research_progress__";

/// Status of a single research step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepStatus {
    /// The phase has started but not yet reported any captured sources.
    Started,
    /// The phase captured one or more sources (or finished for non-capturing
    /// phases like setup/assemble/finalize).
    Done,
    /// The phase reported an error but the session continues gracefully.
    Error,
    /// A candidate was deliberately excluded by a gather policy (low
    /// relevance, too-short extraction) rather than failing on the network.
    /// Tracked separately so fetch-failure counts stay meaningful.
    Excluded,
    /// The step is not required for the selected tier and was skipped.
    Skipped,
}

impl StepStatus {
    /// Icon used in the rendered log list.
    pub fn icon(self) -> &'static str {
        match self {
            Self::Started => ">",
            Self::Done => "[ok]",
            Self::Error => "!",
            Self::Excluded => "-",
            Self::Skipped => "o",
        }
    }
}

/// A single line in the research progress log.
#[derive(Debug, Clone)]
pub struct ResearchStep {
    /// Phase label (e.g. "setup", "web").
    pub phase: &'static str,
    /// Human-readable description (e.g. "3 source(s) captured").
    pub detail: String,
    /// Whether the step is in-progress or complete.
    pub status: StepStatus,
}

/// The detail prefix of the web phase's decomposition line, which lists the
/// queries the topic was split into.
const DECOMPOSED_PREFIX: &str = "decomposed into ";

impl ResearchStep {
    /// Whether this step reports its phase's state.
    ///
    /// The topic's decomposition is logged under the web phase as a finished
    /// step, but it is a sub-step: the searches start after it, so it leaves
    /// the phase running. A rail reading the phase's state skips it.
    ///
    /// # Returns
    ///
    /// `false` for the decomposition line, `true` for every other step.
    #[must_use]
    pub fn reports_phase_state(&self) -> bool {
        !(self.phase == SessionPhase::Web.as_str() && self.detail.starts_with(DECOMPOSED_PREFIX))
    }
}

/// The names under which the engine counts pages, for a card that words them.
pub mod tally {
    pub use codemason_research::recipe::compare::{
        CELLS_FILLED, PAGES_FAILED, PAGES_READ, PAGES_REFUSED, RULES_UNREADABLE,
    };
}

/// The stage in which a report searches the web, one of `REPORT_STAGES`.
const SEARCH_STAGE: &str = "Search";

/// How long a run is silent before [`RecipeProgress::quiet_for`] says so.
pub const QUIET_AFTER: Duration = Duration::from_secs(20);

/// One stage of a run, as its card shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageView {
    /// The stage's name.
    pub label: String,
    /// Where it stands.
    pub state: StageState,
    /// Pieces of work finished in it.
    pub done: usize,
    /// Pieces of work in it; 0 when it has nothing to count.
    pub total: usize,
    /// What it is doing or why it ended, or empty.
    pub note: String,
}

/// One row of a run's card: an option of a comparison, for example.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowView {
    /// Identifies the row within the run.
    pub id: String,
    /// The name shown.
    pub label: String,
    /// Where it stands.
    pub state: StageState,
    /// What it is doing, or empty.
    pub note: String,
    /// Pages read for it.
    pub pages: usize,
    /// Pieces of work finished, such as filled cells.
    pub done: usize,
    /// Pieces of work in all; 0 when there is nothing to count.
    pub total: usize,
}

/// The structured progress of a run: its stages, rows and totals, built from
/// the [`RecipeEvent`]s the engine sends.
///
/// An event replaces what was known; nothing is added up here. Rows and
/// tallies keep the order in which they first appeared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipeProgress {
    /// The stages, in order.
    pub stages: Vec<StageView>,
    /// The rows.
    pub rows: Vec<RowView>,
    /// The running totals: what is counted, and how many.
    pub tallies: Vec<(String, usize)>,
    /// What the run is doing ("scoring Boot space"), or empty. "Waiting for"
    /// and the seconds are for the card to add.
    pub now: String,
    /// Whether the run waits for the model.
    pub waiting: bool,
    /// Sentences about what the run does not do as asked.
    pub notes: Vec<String>,
    /// Whether the run waits for the answer to its question.
    pub question: bool,
    /// When the run last reported anything.
    pub last_event: Instant,
    /// What the finished run found, in one line.
    pub headline: Option<String>,
    /// The file to open: a plain name inside the item's folder.
    pub open: Option<String>,
}

impl RecipeProgress {
    /// Progress with nothing known yet.
    ///
    /// # Arguments
    /// * `now` - when the run reported first.
    #[must_use]
    pub fn new(now: Instant) -> Self {
        Self {
            stages: Vec::new(),
            rows: Vec::new(),
            tallies: Vec::new(),
            now: String::new(),
            waiting: false,
            notes: Vec::new(),
            question: false,
            last_event: now,
            headline: None,
            open: None,
        }
    }

    /// Take in one change that arrived at `now`.
    ///
    /// [`RecipeEvent::Stages`] starts over: a run that asked a question first
    /// runs again from its first stage. A stage that was never announced is
    /// ignored, and so is a file to open that is not a plain name.
    ///
    /// Every text becomes one short line without control characters: notes hold
    /// what a provider answered, which can be a whole web page.
    pub fn apply(&mut self, event: RecipeEvent, now: Instant) {
        self.last_event = now;
        match event {
            RecipeEvent::Stages { labels } => {
                *self = Self::new(now);
                self.stages = labels
                    .into_iter()
                    .map(|label| StageView {
                        label,
                        state: StageState::Waiting,
                        done: 0,
                        total: 0,
                        note: String::new(),
                    })
                    .collect();
            }
            RecipeEvent::Stage {
                index,
                state,
                done,
                total,
                note,
            } => match self.stages.get_mut(index) {
                Some(stage) => {
                    stage.state = state;
                    stage.done = done;
                    stage.total = total;
                    stage.note = plain_note(&note);
                }
                None => tracing::debug!(index, "research: progress for an unknown stage"),
            },
            RecipeEvent::Row {
                id,
                label,
                state,
                note,
                pages,
                done,
                total,
            } => {
                let row = RowView {
                    id,
                    label: plain_line(&label, MAX_LABEL),
                    state,
                    note: plain_note(&note),
                    pages,
                    done,
                    total,
                };
                match self.rows.iter_mut().find(|known| known.id == row.id) {
                    Some(known) => *known = row,
                    None => self.rows.push(row),
                }
            }
            RecipeEvent::Tally { label, count } => {
                match self.tallies.iter_mut().find(|(known, _)| *known == label) {
                    Some((_, known)) => *known = count,
                    None => self.tallies.push((label, count)),
                }
            }
            RecipeEvent::Now { text, waiting } => {
                self.now = plain_line(&text, MAX_NOTE);
                self.waiting = waiting;
            }
            RecipeEvent::Note { text } => {
                let note = plain_line(&without_tags(&text), MAX_LIST_NOTE);
                if !note.is_empty() && !self.notes.contains(&note) {
                    self.notes.push(note);
                }
            }
            RecipeEvent::Question => self.question = true,
            RecipeEvent::Result { headline, open } => {
                self.headline = Some(plain_line(&headline, MAX_NOTE));
                self.open = open.filter(|file| {
                    let plain = is_plain_file_name(file);
                    if !plain {
                        tracing::warn!(file, "research: the file to open is not a plain name");
                    }
                    plain
                });
            }
        }
    }

    /// The stage the run is in, for "Step 4 of 7" on the card and "Research: 4
    /// of 7" on the status bar.
    ///
    /// Every stage counts, skipped ones too, so a stage keeps its number.
    ///
    /// # Returns
    /// The stage's place from 1, the number of stages, and its label:
    /// - the running stage;
    /// - when none runs, the first one still waiting: before the first stage
    ///   that is step 1, and between two stages it is the next one;
    /// - `None` before the stages are known, when no stage is left, and as soon
    ///   as one failed, which is also how a stopped run ends.
    #[must_use]
    pub fn step(&self) -> Option<(usize, usize, &str)> {
        let first = |state| self.stages.iter().position(|stage| stage.state == state);
        if first(StageState::Failed).is_some() {
            return None;
        }
        let index = first(StageState::Running).or_else(|| first(StageState::Waiting))?;
        let stage = self.stages.get(index)?;
        Some((index + 1, self.stages.len(), &stage.label))
    }

    /// The stage called `label`.
    fn stage_named(&self, label: &str) -> Option<&StageView> {
        self.stages.iter().find(|stage| stage.label == label)
    }

    /// How long the run has been silent.
    ///
    /// # Arguments
    /// * `now` - the time to measure to.
    ///
    /// # Returns
    /// The time since the last event once it reaches [`QUIET_AFTER`]; `None`
    /// before that, and for a run with no step to be in (see [`Self::step`]).
    #[must_use]
    pub fn quiet_for(&self, now: Instant) -> Option<Duration> {
        self.step()?;
        let quiet = now.saturating_duration_since(self.last_event);
        (quiet >= QUIET_AFTER).then_some(quiet)
    }

    /// Close what is still open, so that nothing of an ended run looks alive.
    /// The engine does this too; its reports can be lost on the way.
    fn end(&mut self, failed: bool) {
        self.now.clear();
        self.waiting = false;
        self.question = false;
        if failed && self.step().is_some() {
            // Between two stages the run failed in the one it was to start.
            let state = |wanted| move |stage: &StageView| stage.state == wanted;
            let index = self
                .stages
                .iter()
                .position(state(StageState::Running))
                .or_else(|| self.stages.iter().position(state(StageState::Waiting)));
            if let Some(stage) = index.and_then(|index| self.stages.get_mut(index)) {
                stage.state = StageState::Failed;
            }
        }
        let ended = |state| match state {
            StageState::Running if failed => StageState::Failed,
            StageState::Running => StageState::Done,
            StageState::Waiting if !failed => StageState::Skipped,
            StageState::Waiting | StageState::Done | StageState::Skipped | StageState::Failed => {
                state
            }
        };
        for stage in &mut self.stages {
            stage.state = ended(stage.state);
        }
        for row in &mut self.rows {
            row.state = ended(row.state);
        }
    }
}

/// Longest name of a row, in characters.
const MAX_LABEL: usize = 80;

/// Longest other text of a run's card, in characters.
const MAX_NOTE: usize = 200;

/// Longest sentence about a run's list, in characters: it can name every
/// alternative that was left out.
const MAX_LIST_NOTE: usize = 600;

/// `text` on one line of at most `most` characters, without escape sequences
/// and hidden characters. A name in it has its `|` back, which the engine keeps
/// as `\|` for the cells of a table.
fn plain_line(text: &str, most: usize) -> String {
    let text = sanitize_for_display(text).replace("\\|", "|");
    truncate_chars(&plain_text(&text), most)
}

/// `text` with its lines, without escape sequences and hidden characters.
fn plain_lines(text: &str) -> String {
    let text = sanitize_for_display(text);
    text.lines()
        .map(without_hidden)
        .collect::<Vec<_>>()
        .join("\n")
}

/// A stage's or row's note, or a run's error, as one short line. It has no
/// escape sequences and hidden characters, and none of the tags of a page that a
/// server sent as its error.
///
/// # Arguments
/// * `text` - the note or the error.
#[must_use]
pub fn plain_note(text: &str) -> String {
    plain_line(&without_tags(text), MAX_NOTE)
}

/// `text` with a space for each of its tags, in one pass: an error can be a
/// whole page.
fn without_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        let (before, tag) = rest.split_at(at);
        out.push_str(before);
        let opens = |c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!');
        if !tag[1..].starts_with(opens) {
            out.push('<');
            rest = &tag[1..];
            continue;
        }
        let Some(end) = tag.find('>') else {
            // No tag ends after this.
            rest = tag;
            break;
        };
        out.push(' ');
        rest = &tag[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Whether `file` names a file and nothing else: no folder, no drive, no `..`.
fn is_plain_file_name(file: &str) -> bool {
    // By hand and not with `Path`, which knows the separators of this
    // platform only.
    !file.is_empty() && file != "." && file != ".." && !file.contains(['/', '\\', ':', '\0'])
}

/// Accumulated progress for a single `/research create` run.
#[derive(Debug, Clone)]
pub struct ResearchProgress {
    /// Research item name (e.g. "rust-async").
    pub name: String,
    /// Research topic string.
    pub topic: String,
    /// Selected run options (mode/format/tier/depth/...), rendered once at
    /// the top of the log so users can verify the configuration at a glance.
    pub options: Option<String>,
    /// The command line that started the run, rendered at the top of the log
    /// so the run's card says what produced it instead of a separate message
    /// in the transcript.
    pub invocation: Option<String>,
    /// Lines about the run that are not pipeline steps (a config warning, a
    /// second command refused while it runs), rendered after the steps.
    ///
    /// Kept apart from [`Self::steps`] so they never touch the phase
    /// bookkeeping: a note is not a phase state, and a note pushed between a
    /// phase's start and its end must not stop the end updating that row.
    pub notes: Vec<String>,
    /// Ordered log of steps emitted so far.
    pub steps: Vec<ResearchStep>,
    /// Total source count once the run completes.
    pub total_sources: Option<usize>,
    /// Whether the run has finished (final `Done` event received).
    pub done: bool,
    /// Number of URLs/pages successfully fetched in the web phase.
    pub fetched_count: usize,
    /// Number of URLs/pages that failed to fetch in the web phase (network
    /// errors and timeouts only; policy exclusions are counted in
    /// [`Self::excluded_live`]).
    pub failed_count: usize,
    /// Number of live (mid-run) URLs excluded by gather policy (low
    /// relevance, too-short extraction). Superseded by the final
    /// `excluded_count` once the run completes.
    pub excluded_live: usize,
    /// Local files captured with `--use-local` (R-24): counted, not logged,
    /// so a large repository does not flood the steps.
    pub local_count: usize,
    /// Specs referenced with `--use-specs`, counted like
    /// [`Self::local_count`].
    pub spec_count: usize,
    /// How many web sub-queries the topic was decomposed into, once the
    /// `QueriesDecomposed` event has reported them (R-30).
    pub queries_total: Option<usize>,
    /// How many of those sub-queries have finished searching (R-30):
    /// counted, not logged, like [`Self::local_count`].
    pub queries_done: usize,
    /// When the tracker was built, which is when the run started: the card's
    /// header states the time since (R-30).
    pub started_at: std::time::Instant,
    /// How many times the run's transcript message has been rewritten
    /// (R-24). Read by tests and diagnostics to check the refresh throttle.
    pub message_refreshes: u64,
    /// When the run's message was last rewritten (R-24).
    pub last_refresh: Option<std::time::Instant>,
    /// An update the throttle held back, which housekeeping writes once the
    /// interval has passed if no later event does first (R-24).
    pub refresh_pending: bool,
    /// The log's length and last step status when the message was last
    /// rewritten: a new or changed log line always refreshes, while an
    /// update that only moves a counter waits for the throttle (R-24).
    pub last_refresh_log: Option<(usize, Option<StepStatus>)>,
    /// Where the run's message last was in the transcript, checked before
    /// use since messages can be trimmed (R-24).
    pub message_index: Option<usize>,
    /// Number of recovered PDF documents.
    pub pdf_count: usize,
    /// Number of recovered YouTube transcripts / video URLs.
    pub youtube_count: usize,
    /// Number of web sources fetched but excluded for low relevance.
    pub excluded_count: usize,
    /// Wall-clock deadline for the active web-gathering phase. When set,
    /// the TUI renders a live countdown from this instant (FR-010, FR-013).
    /// Cleared when the web phase ends or the deadline is reached.
    pub web_phase_deadline: Option<std::time::Instant>,
    /// The window the web phase was given, in seconds, as `web_phase_start`
    /// reported it.
    ///
    /// Stored beside [`Self::web_phase_deadline`] so a surface can draw the
    /// phase's elapsed share as a determinate bar instead of re-deriving the
    /// window from the deadline alone, which it cannot: the deadline says when
    /// the phase ends, not when it began. Cleared with the deadline.
    pub web_phase_secs: Option<u64>,
    /// The stage rows of a `/research deck` run (spec `diffdeck` FR-031).
    ///
    /// Empty for every other research command. A deck run's progress is a
    /// fixed stage list rather than an append-only log, so it is tracked
    /// separately from [`Self::steps`] and rendered in stage order beneath the
    /// same header, which keeps one message per run in the window.
    pub deck: Option<DeckTracker>,
    /// Whether the run ends with its finalize-phase `Done` step rather than
    /// a final source count. `/research cluster` reports no count, so its
    /// tracker is built with [`Self::completing_at_finalize`]; a session run
    /// also reports a finalize-phase `Done` ("tier done") before its count,
    /// so for it that step is not the end.
    pub completes_at_finalize: bool,
    /// The session that started this run, stamped when app-core registers it.
    ///
    /// A frontend resolves a run's progress message against its live tracker by
    /// name *and* owning session: [`App::research_progress`] is app-wide while a
    /// message belongs to one session's transcript, so a second session starting
    /// a run under the same name must not be drawn over the first session's
    /// finished log.
    ///
    /// [`App::research_progress`]: crate::app::App#structfield.research_progress
    pub session_id: Option<String>,
    /// The `research/` directory of the project the run was started in, so
    /// a project's Research List merges only its own live runs: the tracker
    /// list spans every session, and two projects can share an item name.
    pub research_root: Option<std::path::PathBuf>,
    /// The run's stages, rows and totals. `None` until the run reports its
    /// stages, and always for a cluster or deck run.
    pub recipe: Option<RecipeProgress>,
    /// What the run produces, from its request. An update learns it when the
    /// item has been read; until then it reads as a report.
    pub kind: ResearchKind,
    /// When the item was created that this failed run made itself: Retry then
    /// runs that item again. `None` for a run that found the item there or made
    /// none, and for one that has not failed.
    pub made_item: Option<chrono::DateTime<chrono::Utc>>,
    /// The error that the run ended with, as one short plain line without the
    /// run's own name. The last step has the whole text.
    pub failure: Option<String>,
}

impl ResearchProgress {
    /// Build a fresh tracker for a new research run.
    pub fn new(name: impl Into<String>, topic: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            topic: topic.into(),
            options: None,
            invocation: None,
            notes: Vec::new(),
            steps: Vec::new(),
            total_sources: None,
            done: false,
            fetched_count: 0,
            failed_count: 0,
            excluded_live: 0,
            local_count: 0,
            spec_count: 0,
            queries_total: None,
            queries_done: 0,
            started_at: std::time::Instant::now(),
            message_refreshes: 0,
            last_refresh: None,
            refresh_pending: false,
            last_refresh_log: None,
            message_index: None,
            pdf_count: 0,
            youtube_count: 0,
            excluded_count: 0,
            web_phase_deadline: None,
            web_phase_secs: None,
            deck: None,
            completes_at_finalize: false,
            session_id: None,
            research_root: None,
            recipe: None,
            kind: ResearchKind::Report,
            made_item: None,
            failure: None,
        }
    }

    /// This tracker, for a run of type `kind` (see [`Self::kind`]).
    #[must_use]
    pub fn with_kind(mut self, kind: ResearchKind) -> Self {
        self.kind = kind;
        self
    }

    /// Take in one change of the run's stages, rows or totals. It adds no
    /// line to the log.
    pub fn apply_recipe(&mut self, event: RecipeEvent) {
        let now = Instant::now();
        self.recipe
            .get_or_insert_with(|| RecipeProgress::new(now))
            .apply(event, now);
        let search = self.recipe.as_ref();
        let search = search.and_then(|recipe| recipe.stage_named(SEARCH_STAGE));
        if search.is_some_and(|stage| stage.state.is_finished()) {
            self.clear_web_deadline();
        }
    }

    /// This tracker, recording `invocation` as the command that started it
    /// (see [`Self::invocation`]).
    #[must_use]
    pub fn with_invocation(mut self, invocation: impl Into<String>) -> Self {
        self.invocation = Some(invocation.into());
        self
    }

    /// This tracker, ending at its finalize-phase `Done` step (see
    /// [`Self::completes_at_finalize`]).
    #[must_use]
    pub fn completing_at_finalize(mut self) -> Self {
        self.completes_at_finalize = true;
        self
    }

    /// Whether the run is still going.
    ///
    /// A deck run is going until its tracker is finished (completed or
    /// failed); any other run until it is done (its final source count, a
    /// failure, or the finalize step of a run that ends there).
    #[must_use]
    pub fn is_running(&self) -> bool {
        match &self.deck {
            Some(deck) => !deck.finished,
            None => !self.done,
        }
    }

    /// Whether the run waits for the reader to answer its question.
    ///
    /// The engine says so ([`RecipeEvent::Question`]) after it has ended its
    /// stages, and starts them over with the answer; the run itself goes on. A
    /// stage that failed is no sign of a question: a run that is stopped or fails
    /// ends its stages too, some time before it ends.
    #[must_use]
    pub fn waits_for_answer(&self) -> bool {
        let recipe = self.recipe.as_ref();
        self.is_running() && recipe.is_some_and(|recipe| recipe.question)
    }

    /// Whether the run has ended its stages, stopped or failed, and only settles
    /// its item before it ends.
    #[must_use]
    pub fn is_ending(&self) -> bool {
        let failed = |stage: &StageView| stage.state == StageState::Failed;
        let recipe = self.recipe.as_ref();
        self.is_running()
            && !self.waits_for_answer()
            && recipe.is_some_and(|recipe| recipe.stages.iter().any(failed))
    }

    /// When the web search of a report stops at the latest, while it searches:
    /// the clock starts while the run still plans.
    #[must_use]
    pub fn web_search_ends(&self) -> Option<Instant> {
        let stage = self.recipe.as_ref()?.stage_named(SEARCH_STAGE)?;
        self.web_phase_deadline
            .filter(|_| stage.state == StageState::Running)
    }

    /// How deep the run goes, from the options it reported; `None` before it
    /// has. A run given no depth is a standard one.
    #[must_use]
    pub fn depth(&self) -> Option<Depth> {
        let named = self
            .options
            .as_ref()?
            .split(", ")
            // An address or a path can hold anything.
            .take_while(|part| !part.starts_with("from-"))
            .find_map(|part| part.strip_prefix("depth: "));
        named.map_or(Some(Depth::Standard), Depth::parse)
    }

    /// The log's shape the refresh throttle compares: its length and its
    /// last step's status (R-24).
    #[must_use]
    pub fn log_shape(&self) -> (usize, Option<StepStatus>) {
        (self.steps.len(), self.steps.last().map(|s| s.status))
    }

    /// Apply a parsed step update, appending or completing a step.
    ///
    /// Per-URL web capture/failure/exclusion events are accumulated as counts
    /// so the rendered log stays compact.
    /// A run built with [`Self::completing_at_finalize`] is done once its
    /// finalize phase reports `Done`.
    pub fn apply(&mut self, phase: SessionPhase, status: StepStatus, detail: impl Into<String>) {
        self.apply_at(phase, status, detail, Instant::now());
    }

    /// [`Self::apply`] for an update that arrived at `now`.
    pub fn apply_at(
        &mut self,
        phase: SessionPhase,
        status: StepStatus,
        detail: impl Into<String>,
        now: Instant,
    ) {
        if let Some(recipe) = self.recipe.as_mut() {
            recipe.last_event = now;
        }
        self.apply_step(phase, status, detail.into());
        if self.completes_at_finalize
            && phase == SessionPhase::Finalize
            && status == StepStatus::Done
        {
            self.done = true;
            self.clear_web_deadline();
        }
    }

    /// Clear the web phase's deadline and the window it was given.
    ///
    /// The two are one fact, so every site that ends the phase's clock - the
    /// deadline notice, the run finishing, the run failing - clears both.
    fn clear_web_deadline(&mut self) {
        self.web_phase_deadline = None;
        self.web_phase_secs = None;
    }

    /// Record one step update (the body of [`Self::apply`]).
    fn apply_step(&mut self, phase: SessionPhase, status: StepStatus, detail: String) {
        // The resolved-options snapshot is stored and rendered once at the
        // top of the log instead of becoming a setup step line.
        if phase == SessionPhase::Setup
            && status == StepStatus::Done
            && let Some(opts) = detail.strip_prefix("options in use: ")
        {
            self.options = Some(opts.to_string());
            return;
        }

        // Accumulate per-URL web results as counts rather than log lines.
        // A searched query is matched first: its text can contain `captured `
        // (`Rust captured variables`), and a capture's detail can carry a
        // language tag before the word (`[EN] captured ...`), so only the
        // query's own prefix tells the two apart.
        if phase == SessionPhase::Web
            && status == StepStatus::Done
            && detail.starts_with("searched ")
        {
            self.queries_done += 1;
            return;
        } else if phase == SessionPhase::Web
            && status == StepStatus::Done
            && detail.contains("captured ")
        {
            self.fetched_count += 1;
            return;
        } else if phase == SessionPhase::Web
            && status == StepStatus::Error
            && detail.starts_with("fetch failed for ")
        {
            self.failed_count += 1;
            return;
        } else if phase == SessionPhase::Web && status == StepStatus::Excluded {
            self.excluded_live += 1;
            return;
        } else if phase == SessionPhase::Local
            && status == StepStatus::Done
            && detail.starts_with("captured ")
        {
            self.local_count += 1;
            return;
        } else if phase == SessionPhase::Specs
            && status == StepStatus::Done
            && detail.starts_with("referenced spec ")
        {
            self.spec_count += 1;
            return;
        }

        // The decomposition stays a log line (it lists the queries); its
        // count is the denominator of the card's `done/total queries`.
        if phase == SessionPhase::Web
            && status == StepStatus::Done
            && let Some(count) = detail
                .strip_prefix(DECOMPOSED_PREFIX)
                .and_then(|rest| rest.split(' ').next())
                .and_then(|n| n.parse::<usize>().ok())
        {
            // An iterative run decomposes every sub-question and
            // `queries_done` counts across all of them, so the total adds up
            // the same way rather than naming only the latest batch.
            self.queries_total = Some(self.queries_total.unwrap_or(0) + count);
        }

        // Render a distinct single-shot deadline notice when the web phase
        // deadline is reached, substituting the live capture count for the
        // stale number the gatherer emitted (FR-012). The event detail is
        // the raw pipeline diagnostic; we rewrite it so the message window
        // shows a clear, quantified notice.
        let is_deadline_event = phase == SessionPhase::Web
            && status == StepStatus::Skipped
            && detail.contains("web_deadline");
        let mut detail = detail;
        if is_deadline_event {
            // Clear the wall-clock deadline first, before rewriting the
            // detail text, so the clear predicate still matches (T-006/T-009).
            self.clear_web_deadline();
            detail = format!(
                "**Web phase deadline reached** - {} source(s) captured before timeout; proceeding to synthesis",
                self.fetched_count
            );
        }

        // Track web-phase deadline state from pipeline-step events.
        // `web_phase_start` carries the effective remaining seconds in its
        // detail text ("web phase deadline: Ns"). We record the wall-clock
        // deadline here so the render path computes remaining time from the
        // stored Instant (FR-010, FR-013).
        if phase == SessionPhase::Web
            && status == StepStatus::Started
            && detail.contains("web_phase_start")
        {
            if let Some(secs) = detail
                .split("deadline: ")
                .nth(1)
                .and_then(|s| s.split('s').next())
                .and_then(|s| s.parse::<u64>().ok())
            {
                self.web_phase_deadline =
                    Some(std::time::Instant::now() + std::time::Duration::from_secs(secs));
                self.web_phase_secs = Some(secs);
            }
        }
        // The web phase has ended when we see the deadline-reached diagnostic.
        // A run that leaves it earlier says so by its stages (`apply_recipe`).
        if phase == SessionPhase::Web && detail.contains("web_deadline") {
            self.clear_web_deadline();
        }
        // If the last step is the same phase and now we're marking it done
        // or skipped, update it in place rather than appending a duplicate
        // line.
        // The decomposition is a sub-step (see `ResearchStep::reports_phase_state`),
        // so it is a line of its own and the phase's `Started` line stays.
        if matches!(status, StepStatus::Done | StepStatus::Skipped)
            && !detail.starts_with(DECOMPOSED_PREFIX)
            && let Some(last) = self.steps.last_mut()
            && last.phase == phase.as_str()
            && last.status == StepStatus::Started
        {
            last.status = status;
            last.detail = detail;
            return;
        }
        self.steps.push(ResearchStep {
            phase: phase.as_str(),
            detail,
            status,
        });
    }

    /// Add a line about the run that is not one of its pipeline events - a
    /// config warning, or a second command refused while it runs - to its card.
    ///
    /// The line goes to [`Self::notes`] (a deck run's to its
    /// [`DeckTracker::notes`], since its card renders stages), never among the
    /// steps, so it changes no phase's state.
    pub fn note(&mut self, status: StepStatus, detail: impl Into<String>) {
        let line = format!("{} {}", status.icon(), detail.into());
        match self.deck.as_mut() {
            Some(deck) => deck.notes.push(line),
            None => self.notes.push(line),
        }
    }

    /// Render the run's card text: a deck run's stage list, or the step log.
    ///
    /// Both carry the run's command line ([`Self::invocation`]).
    #[must_use]
    pub fn render_card(&self) -> String {
        match &self.deck {
            Some(deck) => deck.render_with_command(&self.name, self.invocation.as_deref()),
            None => self.render(),
        }
    }

    /// Mark the run complete with the final source count.
    pub fn finish(
        &mut self,
        total_sources: usize,
        pdf_count: usize,
        youtube_count: usize,
        excluded_count: usize,
    ) {
        self.total_sources = Some(total_sources);
        self.pdf_count = pdf_count;
        self.youtube_count = youtube_count;
        self.excluded_count = excluded_count;
        self.done = true;
        self.clear_web_deadline();
        if let Some(recipe) = self.recipe.as_mut() {
            recipe.end(false);
        }
    }

    /// Mark the run as ended by a failure.
    ///
    /// A failed run never emits the final source-count event, so without
    /// this it would stay "running" and keep any web-phase countdown alive.
    pub fn fail(&mut self) {
        self.done = true;
        let last = self.steps.last();
        self.failure = last
            .filter(|step| step.status == StepStatus::Error)
            .map(|step| {
                let own = format!("{} failed: ", self.name);
                plain_note(step.detail.strip_prefix(&own).unwrap_or(&step.detail))
            });
        self.clear_web_deadline();
        if let Some(recipe) = self.recipe.as_mut() {
            recipe.end(true);
        }
    }

    /// Render the tracker as a markdown log list for the message window.
    pub fn render(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("[research] Research Progress - `{}`\n", self.name));
        out.push_str(&format!("Topic: {}\n", self.topic));
        if let Some(invocation) = &self.invocation {
            out.push_str(&format!("Command: `{invocation}`\n"));
        }
        if let Some(options) = &self.options {
            out.push_str(&format!("Options: {options}\n"));
        }
        out.push('\n');
        let prefix_len = "  XX running  - ".chars().count();
        let continuation = " ".repeat(prefix_len);
        for step in &self.steps {
            let prefix = format!("  {} {:<8} - ", step.status.icon(), step.phase);
            let lines: Vec<&str> = step.detail.lines().collect();
            if lines.is_empty() {
                out.push_str(&prefix);
                out.push('\n');
                continue;
            }
            out.push_str(&prefix);
            out.push_str(lines[0]);
            out.push('\n');
            for line in lines.iter().skip(1) {
                // A markdown table row stays at the margin: indented past
                // three spaces it would read as a code block, not a table.
                if !is_table_row(line) {
                    out.push_str(&continuation);
                }
                out.push_str(line);
                out.push('\n');
            }
        }
        for note in &self.notes {
            out.push_str(&format!("  {note}\n"));
        }
        if self.queries_done > 0 {
            out.push_str(&format!(
                "[totals] Web queries searched: {}{}\n",
                self.queries_done,
                self.queries_total
                    .map(|total| format!(" of {total}"))
                    .unwrap_or_default()
            ));
        }
        if self.local_count > 0 || self.spec_count > 0 {
            out.push_str(&format!(
                "[totals] Local sources: {} file(s), {} spec(s)\n",
                self.local_count, self.spec_count
            ));
        }
        if self.done
            && let Some(total) = self.total_sources
        {
            out.push('\n');
            let mut line = format!("[ok] Complete - {total} source(s)");
            let mut extras = Vec::new();
            if self.pdf_count > 0 {
                extras.push(format!(
                    "{} PDF{}",
                    self.pdf_count,
                    if self.pdf_count == 1 { "" } else { "s" }
                ));
            }
            if self.youtube_count > 0 {
                extras.push(format!(
                    "{} YouTube video{}",
                    self.youtube_count,
                    if self.youtube_count == 1 { "" } else { "s" }
                ));
            }
            if self.excluded_count > 0 {
                extras.push(format!("{} excluded", self.excluded_count));
            }
            if !extras.is_empty() {
                line.push_str(&format!(", including {}", extras.join(" and ")));
            }
            line.push_str(&format!(
                ". Use `/research open {}` to view the result.",
                self.name
            ));
            out.push_str(&line);
        } else if self.fetched_count > 0 || self.failed_count > 0 || self.excluded_live > 0 {
            out.push('\n');
            out.push_str(&format!(
                "[totals] Web fetch totals: {} fetched, {} failed{}",
                self.fetched_count,
                self.failed_count,
                if self.excluded_live > 0 {
                    format!(", {} excluded", self.excluded_live)
                } else {
                    String::new()
                }
            ));
        }
        out
    }
}

/// Whether `line` is a row of a markdown table (`| a | b |`).
///
/// A step detail may carry a table (the web phase's per-engine counts); its
/// rows are kept unindented in [`ResearchProgress::render`] so the transcript
/// draws them as a table, and a surface drawing the log line by line uses this
/// to find them.
#[must_use]
pub fn is_table_row(line: &str) -> bool {
    let line = line.trim();
    line.len() > 1 && line.starts_with('|') && line.ends_with('|')
}

/// JSON payload carried inside an [`Event::AgentNotice`] message.
///
/// Fields are owned `String`s so the payload can be deserialised from a borrowed
/// message buffer without lifetime issues.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct ProgressPayload {
    name: String,
    topic: String,
    phase: String,
    status: String,
    detail: String,
    total_sources: Option<usize>,
    pdf_count: usize,
    youtube_count: usize,
    excluded_count: usize,
    /// A change of the run's stages, rows or totals. The message then carries
    /// no step: `phase`, `status` and `detail` say nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recipe: Option<RecipeEvent>,
    /// The run's type, in the message that reports what an update replays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kind: Option<ResearchKind>,
    /// [`ResearchProgress::made_item`], in the message before the end of a run
    /// that failed. The message carries no step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    made_item: Option<chrono::DateTime<chrono::Utc>>,
}

fn encode_payload(payload: ProgressPayload) -> String {
    let json = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string());
    format!("{PROGRESS_SENTINEL}{json}")
}

/// Encode a simple cluster-run progress update as a sentinel-prefixed
/// `AgentNotice` message.
///
/// This is a lightweight alternative to [`encode_progress_event`] for the
/// `/research cluster` command, which does not use a full research session but
/// still needs live phase/status reporting (FR-013).
pub fn encode_cluster_progress_event(
    name: &str,
    topic: &str,
    phase: SessionPhase,
    status: &str,
    detail: &str,
) -> String {
    encode_payload(step_payload(name, topic, phase, status, detail))
}

/// A payload with one step and no counts.
fn step_payload(
    name: &str,
    topic: &str,
    phase: SessionPhase,
    status: &str,
    detail: &str,
) -> ProgressPayload {
    ProgressPayload {
        name: name.to_string(),
        topic: topic.to_string(),
        phase: phase.as_str().to_string(),
        status: status.to_string(),
        detail: detail.to_string(),
        total_sources: None,
        pdf_count: 0,
        youtube_count: 0,
        excluded_count: 0,
        recipe: None,
        kind: None,
        made_item: None,
    }
}

/// Encode that the run which is about to end as failed made its item itself.
///
/// # Arguments
/// * `name` - the research item.
/// * `created` - when it was created, by its own report.
pub(crate) fn encode_made_item(name: &str, created: chrono::DateTime<chrono::Utc>) -> String {
    encode_payload(ProgressPayload {
        made_item: Some(created),
        ..step_payload(name, name, SessionPhase::Finalize, "started", "")
    })
}

/// Encode the setup step of a run whose request was read from its item: what
/// it does, and the type it is of.
///
/// # Arguments
/// * `name` - the research item.
/// * `detail` - the step's line.
/// * `kind` - the type of the request.
pub(crate) fn encode_run_kind(name: &str, detail: &str, kind: ResearchKind) -> String {
    encode_payload(ProgressPayload {
        kind: Some(kind),
        ..step_payload(name, name, SessionPhase::Setup, "done", detail)
    })
}

/// Encode a [`SessionEvent`] plus run metadata as a sentinel-prefixed
/// `AgentNotice` message string.
///
/// A [`SessionEvent::Recipe`] travels whole, with no step beside it.
pub fn encode_progress_event(name: &str, topic: &str, event: &SessionEvent) -> String {
    let (phase, status, detail, total_sources, pdf_count, youtube_count, excluded_count) =
        match event {
            SessionEvent::Phase { phase } => {
                (*phase, "started", phase_description(*phase), None, 0, 0, 0)
            }
            SessionEvent::QueriesDecomposed { queries } => {
                let detail = if queries.is_empty() {
                    "no decomposition".to_string()
                } else {
                    format!(
                        "decomposed into {} quer{}:\n  - {}",
                        queries.len(),
                        if queries.len() == 1 { "y" } else { "ies" },
                        queries.join("\n  - ")
                    )
                };
                (SessionPhase::Web, "queries", detail, None, 0, 0, 0)
            }
            // Counted by the tracker (R-30), never logged: the card states
            // done/total queries instead of a line per query.
            SessionEvent::WebQuerySearched { query } => (
                SessionPhase::Web,
                "query_searched",
                format!("searched {}", sanitize_for_display(query)),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::WebSearchFailed { error } => (
                SessionPhase::Web,
                "error",
                format!("web search failed: {}", sanitize_for_display(error)),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::WebFetchFailed { url, error } => (
                SessionPhase::Web,
                "failed_url",
                format!(
                    "fetch failed for {}: {}",
                    sanitize_for_display(url),
                    sanitize_for_display(error)
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::WebPageRefused { url, reason, .. } => (
                SessionPhase::Web,
                "refused_url",
                format!(
                    "not read {}: {}",
                    sanitize_for_display(url),
                    sanitize_for_display(reason)
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::WebSourceExcluded { url, reason } => (
                SessionPhase::Web,
                "excluded_url",
                format!(
                    "excluded {}: {}",
                    sanitize_for_display(url),
                    sanitize_for_display(reason)
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::WebCaptured {
                url,
                title,
                search_tool: _,
                search_engine: _,
                body_preview: _,
                language: _,
                oa_recovery: _,
                media_type: _,
            } => (
                SessionPhase::Web,
                "captured",
                format!(
                    "captured {} - {}",
                    sanitize_for_display(url),
                    sanitize_for_display(title)
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::FromUrlBodyPreview { url, body_preview } => (
                SessionPhase::Setup,
                "preview",
                format!(
                    "--from-url body preview for {}:\n{}",
                    sanitize_for_display(url),
                    sanitize_for_display(body_preview)
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::FromFileBodyPreview { path, body_preview } => (
                SessionPhase::Setup,
                "preview",
                format!(
                    "--from-file body preview for {}:\n{}",
                    sanitize_for_display(path),
                    sanitize_for_display(body_preview)
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::LocalCaptured { path, score } => (
                SessionPhase::Local,
                "captured",
                format!("captured {} (score {})", sanitize_for_display(path), score),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::SpecCaptured { spec_id } => (
                SessionPhase::Specs,
                "captured",
                format!("referenced spec {}", sanitize_for_display(spec_id)),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::Synthesis(SynthesisEvent::SynthesizeResult { outcome, detail }) => {
                let detail = match (outcome, detail) {
                    // An LLM synthesis carries a detail only as a warning,
                    // such as an answer cut off at the output limit (R-16).
                    (SynthesizeOutcome::Llm, Some(warning)) => {
                        format!("LLM analysis applied - warning: {warning}")
                    }
                    (SynthesizeOutcome::Llm, None) => "LLM analysis applied".to_string(),
                    (SynthesizeOutcome::FallbackEmpty, _) => {
                        "LLM returned empty content - using mechanical fallback".to_string()
                    }
                    (SynthesizeOutcome::FallbackError, Some(msg)) => {
                        format!("LLM synthesis failed: {msg} - using mechanical fallback")
                    }
                    (SynthesizeOutcome::FallbackError, None) => {
                        "LLM synthesis failed - using mechanical fallback".to_string()
                    }
                    (SynthesizeOutcome::NoLlm, _) => {
                        "no LLM engine configured - using mechanical fallback".to_string()
                    }
                };
                (SessionPhase::Synthesize, "done", detail, None, 0, 0, 0)
            }
            SessionEvent::SupervisorPlanUpdated { sub_topics } => (
                SessionPhase::SupervisorPlan,
                "started",
                format!(
                    "supervisor plan with {} sub-topic(s): {}",
                    sub_topics.len(),
                    sub_topics.join(", ")
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::CompetitiveEntities {
                entities,
                criteria,
                inferred,
            } => (
                SessionPhase::SupervisorPlan,
                "entities",
                format!(
                    "competitive set (inferred={}): {} | criteria: {}",
                    inferred,
                    entities.join(", "),
                    if criteria.is_empty() {
                        "none".to_string()
                    } else {
                        criteria.join(", ")
                    }
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::ResearcherSpawned { id, sub_topic } => (
                SessionPhase::SupervisorDelegate,
                "started",
                format!("spawned researcher {id}: {sub_topic}"),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::ResearcherProgress {
                id,
                status,
                detail,
                sources_found,
            } => (
                SessionPhase::SupervisorDelegate,
                status.as_str(),
                format!("researcher {id}: {detail} ({sources_found} source(s))"),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::ResearcherNote { id, note } => (
                SessionPhase::SupervisorDelegate,
                "note",
                format!("researcher {id} note: {note}"),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::ResearcherCompleted { id, summary } => (
                SessionPhase::SupervisorDelegate,
                "done",
                format!("researcher {id} completed: {summary}"),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::SupervisorMerged { findings_count } => (
                SessionPhase::SupervisorSynthesize,
                "done",
                format!("merged {findings_count} researcher finding(s)"),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::Done {
                total_sources,
                pdf_count,
                youtube_count,
                excluded_count,
            } => (
                SessionPhase::Finalize,
                "done",
                "marked complete".to_string(),
                Some(*total_sources),
                *pdf_count,
                *youtube_count,
                *excluded_count,
            ),
            SessionEvent::RunStep {
                step,
                status,
                detail,
            } => (
                run_step_phase(step),
                run_step_status(status),
                // It can quote the topic, a file or a page.
                plain_lines(&format!(
                    "pipeline step: {step}{}",
                    detail
                        .as_ref()
                        .map(|d| format!(" ({d})"))
                        .unwrap_or_default()
                )),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::TierDone {
                completed,
                skipped,
                failed,
            } => (
                SessionPhase::Finalize,
                "tier done",
                format!(
                    "pipeline complete: {completed} completed, {skipped} skipped, {failed} failed"
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::ConfigSnapshot {
                mode,
                output_format,
                depth,
                iterations,
                tier,
                from_urls,
                from_files,
            } => {
                let mut parts = vec![format!("mode: {mode}")];
                parts.push(format!("output format: {output_format}"));
                if let Some(t) = tier {
                    parts.push(format!("tier: {t}"));
                }
                if let Some(d) = depth {
                    parts.push(format!("depth: {d}"));
                }
                if let Some(i) = iterations {
                    parts.push(format!("iterations: {i}"));
                }
                if !from_urls.is_empty() {
                    let urls_display = from_urls
                        .iter()
                        .map(|u| sanitize_for_display(u))
                        .collect::<Vec<_>>()
                        .join(", ");
                    parts.push(format!("from-url: {urls_display}"));
                }
                if !from_files.is_empty() {
                    let files_display = from_files
                        .iter()
                        .map(|p| sanitize_for_display(p))
                        .collect::<Vec<_>>()
                        .join(", ");
                    parts.push(format!("from-file: {files_display}"));
                }
                (
                    SessionPhase::Setup,
                    "config",
                    format!("options in use: {}", parts.join(", ")),
                    None,
                    0,
                    0,
                    0,
                )
            }
            SessionEvent::Synthesis(SynthesisEvent::SynthesisAudit { audit }) => (
                SessionPhase::Synthesize,
                "done",
                format!(
                    "synthesis audit: {}/100 - {}",
                    audit.overall_score, audit.recommendation
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::Analysis(AnalysisEvent::CorpusCritic { report }) => (
                SessionPhase::Synthesize,
                "done",
                format!(
                    "corpus critic: {}/100 ({}) - {} issue(s), {} gap(s)",
                    report.score,
                    if report.passed { "pass" } else { "review" },
                    report.issues.len(),
                    report.gaps.len()
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::Analysis(AnalysisEvent::GapFetch { result }) => (
                SessionPhase::Synthesize,
                "done",
                format!(
                    "gap-fill fetch: {} new source(s) from {} query(s) {}",
                    result.new_sources,
                    result.queries.len(),
                    if result.attempted { "" } else { "(skipped)" }
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::Synthesis(SynthesisEvent::SurgicalPatch { result }) => (
                SessionPhase::Synthesize,
                "done",
                format!(
                    "surgical patch: {} -> {} ({} patch(es), {} applied)",
                    result.score_before,
                    result.score_after,
                    result.patches.len(),
                    result.patches.iter().filter(|p| p.applied).count()
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::Synthesis(SynthesisEvent::CiteCheck { result }) => (
                SessionPhase::Synthesize,
                if result.passed { "done" } else { "error" },
                format!(
                    "cite check: {} citation(s) checked - {} (gate {})",
                    result.checked,
                    if result.passed {
                        "pass"
                    } else {
                        "CITATION_VERIFICATION_FAILED"
                    },
                    if result.gate_open { "open" } else { "closed" }
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::Synthesis(SynthesisEvent::Polish { result }) => (
                SessionPhase::Synthesize,
                "done",
                format!(
                    "polish: {} control char(s), {} whitespace run(s), {} empty paragraph(s) changed",
                    result.control_chars_removed,
                    result.whitespace_normalized,
                    result.empty_paragraphs_removed
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::Synthesis(SynthesisEvent::ReadabilityAudit { result }) => (
                SessionPhase::Synthesize,
                if result.passed { "done" } else { "error" },
                format!(
                    "readability audit: {}/100 - {} issue(s), {} recommendation(s)",
                    result.score,
                    result.issues.len(),
                    result.recommendations.len()
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::Synthesis(SynthesisEvent::Evaluation { scorecard }) => (
                SessionPhase::Synthesize,
                "done",
                if scorecard.error.is_some() {
                    "self-evaluation: failed".to_string()
                } else {
                    format!(
                        "self-evaluation: {}/100 (Q {} R {} G {} C {} S {})",
                        scorecard.overall,
                        scorecard.quality,
                        scorecard.relevance,
                        scorecard.groundedness,
                        scorecard.completeness,
                        scorecard.structure
                    )
                },
                None,
                0,
                0,
                0,
            ),
            SessionEvent::PlanUpdated { sub_questions } => (
                SessionPhase::Setup,
                "done",
                format!("plan updated: {} sub-question(s)", sub_questions.len()),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::SubQuestionStatusChanged { id, status } => (
                SessionPhase::Web,
                "done",
                format!(
                    "sub-question {}: {}",
                    sanitize_for_display(id),
                    sanitize_for_display(status)
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::SourceFailed { source, error } => (
                SessionPhase::Web,
                "error",
                match source {
                    Some(s) => format!(
                        "source failed: {} - {}",
                        sanitize_for_display(s),
                        sanitize_for_display(error)
                    ),
                    None => format!("source failed: {}", sanitize_for_display(error)),
                },
                None,
                0,
                0,
                0,
            ),
            SessionEvent::Synthesis(SynthesisEvent::CriticResult { score, gaps }) => (
                SessionPhase::Synthesize,
                "done",
                match score {
                    Some(s) => format!("critic: {s}/100 - {} gap(s)", gaps.len()),
                    None => format!("critic: {} gap(s)", gaps.len()),
                },
                None,
                0,
                0,
                0,
            ),
            SessionEvent::VerificationResult { passed, issues } => (
                SessionPhase::Synthesize,
                if *passed { "done" } else { "error" },
                format!(
                    "verification: {} - {} issue(s)",
                    if *passed { "pass" } else { "fail" },
                    issues.len()
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::IterationCompleted { iteration, score } => (
                SessionPhase::Synthesize,
                "done",
                match score {
                    Some(s) => format!("iteration {iteration} complete (score {s})"),
                    None => format!("iteration {iteration} complete"),
                },
                None,
                0,
                0,
                0,
            ),
            SessionEvent::FollowUpQueries { queries } => (
                SessionPhase::Web,
                "queries",
                format!("{} follow-up querie(s) generated", queries.len()),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::Analysis(AnalysisEvent::ContradictionGraph {
                edges,
                sources_scanned,
            }) => (
                SessionPhase::Synthesize,
                "done",
                format!(
                    "contradiction graph: {} edge(s) from {sources_scanned} source(s)",
                    edges.len()
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::Analysis(AnalysisEvent::LociAnalysis {
                loci,
                sources_scanned,
            }) => (
                SessionPhase::Synthesize,
                "done",
                format!(
                    "loci analysis: {} dimension(s) from {sources_scanned} source(s)",
                    loci.loci.len()
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::Analysis(AnalysisEvent::DepthInvestigation { investigations }) => (
                SessionPhase::Synthesize,
                "done",
                format!(
                    "depth investigation: {} loci classified",
                    investigations.len()
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::Analysis(AnalysisEvent::CrossLocusReconcile { reconcile }) => (
                SessionPhase::Synthesize,
                "done",
                format!("cross-locus reconcile: {} pair(s)", reconcile.pairs.len()),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::Analysis(AnalysisEvent::SourceTensions { tensions }) => (
                SessionPhase::Synthesize,
                "done",
                format!("source tensions: {} recorded", tensions.tensions.len()),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::Analysis(AnalysisEvent::EvidenceDigest { digest }) => (
                SessionPhase::Synthesize,
                "done",
                format!(
                    "evidence digest: {} claim(s) from {} source(s)",
                    digest.claims.len(),
                    digest.sources_scanned
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::Analysis(AnalysisEvent::TripleDraft { draft }) => (
                SessionPhase::Synthesize,
                "done",
                format!(
                    "triple draft: {} candidate(s) produced",
                    draft.candidates.len()
                ),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::NeedsClarification { question } => (
                SessionPhase::Setup,
                "needs_clarification",
                format!("clarification needed: {}", sanitize_for_display(question)),
                None,
                0,
                0,
                0,
            ),
            SessionEvent::Recipe(change) => {
                return encode_payload(ProgressPayload {
                    recipe: Some(change.clone()),
                    ..step_payload(name, topic, SessionPhase::Setup, "event", "")
                });
            }
        };
    let payload = ProgressPayload {
        name: name.to_string(),
        topic: topic.to_string(),
        phase: phase.as_str().to_string(),
        status: status.to_string(),
        detail,
        total_sources,
        pdf_count,
        youtube_count,
        excluded_count,
        recipe: None,
        kind: None,
        made_item: None,
    };
    encode_payload(payload)
}

/// Map a pipeline-step name to the session phase that owns it.
///
/// Decompose, width-sweep, the phase-start countdown trigger, and the
/// web-deadline diagnostic run during web gathering; every other manifest
/// step belongs to the synthesize pipeline. Ad-hoc steps (e.g.
/// `vault_sufficient`) also surface during setup.
fn run_step_phase(step: &str) -> SessionPhase {
    match step {
        "decompose" | "width_sweep" | "web_deadline" | "web_phase_start" => SessionPhase::Web,
        "vault_sufficient" => SessionPhase::Setup,
        "supervisor_plan" => SessionPhase::SupervisorPlan,
        "supervisor_delegate" => SessionPhase::SupervisorDelegate,
        "supervisor_synthesize" => SessionPhase::SupervisorSynthesize,
        "supervisor_finalize" => SessionPhase::SupervisorFinalize,
        _ => SessionPhase::Synthesize,
    }
}

/// Map a run-manifest pipeline status string to a TUI step status.
///
/// Unknown statuses fall through to `'event'`, which decodes as
/// [`StepStatus::Done`] while keeping the detail visible in the log.
fn run_step_status(status: &str) -> &str {
    match status {
        "pending" | "in_progress" => "started",
        "completed" => "done",
        "failed" => "error",
        "skipped" => "skipped",
        _ => "event",
    }
}

/// Human-readable description for a phase-start event.
fn phase_description(phase: SessionPhase) -> String {
    match phase {
        SessionPhase::Setup => "creating research item".to_string(),
        SessionPhase::Web => "searching the web".to_string(),
        SessionPhase::Local => "scanning project files".to_string(),
        SessionPhase::Specs => "cross-referencing specs".to_string(),
        SessionPhase::Synthesize => "synthesizing analysis with LLM".to_string(),
        SessionPhase::Assemble => "assembling RESEARCH.md".to_string(),
        SessionPhase::Finalize => "finalizing".to_string(),
        SessionPhase::SupervisorPlan => "supervisor planning".to_string(),
        SessionPhase::SupervisorDelegate => "supervisor delegating".to_string(),
        SessionPhase::SupervisorSynthesize => "supervisor synthesizing".to_string(),
        SessionPhase::SupervisorFinalize => "supervisor finalizing".to_string(),
    }
}

/// Parsed result of decoding a sentinel-prefixed message.
#[derive(Debug, Clone)]
pub struct DecodedProgress {
    /// Research item name.
    pub name: String,
    /// Research topic.
    pub topic: String,
    /// Phase the event belongs to.
    pub phase: SessionPhase,
    /// Step status (started or done).
    pub status: StepStatus,
    /// Human-readable detail line.
    pub detail: String,
    /// Total source count, present only on the final `Done` event.
    pub total_sources: Option<usize>,
    /// Number of recovered PDF documents.
    pub pdf_count: usize,
    /// Number of recovered YouTube transcripts / video URLs.
    pub youtube_count: usize,
    /// Number of web sources fetched but excluded for low relevance.
    pub excluded_count: usize,
    /// A change of the run's stages, rows or totals. When set, the message
    /// reports no step.
    pub recipe: Option<RecipeEvent>,
    /// The run's type, when the message states it.
    pub kind: Option<ResearchKind>,
    /// When the run made its item, in a message that says that alone.
    pub made_item: Option<chrono::DateTime<chrono::Utc>>,
}

/// Try to decode an [`Event::AgentNotice`] message as a research progress
/// update. Returns `None` if the message is not sentinel-prefixed or the
/// payload is malformed.
///
/// [`Event::AgentNotice`]: codemason_types::event::Event::AgentNotice
pub fn decode_progress_event(message: &str) -> Option<DecodedProgress> {
    let rest = message.strip_prefix(PROGRESS_SENTINEL)?;
    let payload: ProgressPayload = serde_json::from_str(rest).ok()?;
    let phase = parse_phase(&payload.phase)?;
    let status = match payload.status.as_str() {
        "started" | "in_progress" | "pending" => StepStatus::Started,
        "completed" | "captured" | "done" | "queries" | "query_searched" | "preview" | "config"
        | "event" | "tier done" => StepStatus::Done,
        "failed" | "failed_url" | "error" => StepStatus::Error,
        "excluded_url" | "refused_url" => StepStatus::Excluded,
        "skipped" => StepStatus::Skipped,
        _ => return None,
    };
    Some(DecodedProgress {
        name: payload.name,
        topic: payload.topic,
        phase,
        status,
        detail: payload.detail,
        total_sources: payload.total_sources,
        pdf_count: payload.pdf_count,
        youtube_count: payload.youtube_count,
        excluded_count: payload.excluded_count,
        recipe: payload.recipe,
        kind: payload.kind,
        made_item: payload.made_item,
    })
}

/// Map a phase string back to a [`SessionPhase`].
fn parse_phase(s: &str) -> Option<SessionPhase> {
    Some(match s {
        "setup" => SessionPhase::Setup,
        "web" => SessionPhase::Web,
        "local" => SessionPhase::Local,
        "specs" => SessionPhase::Specs,
        "synthesize" => SessionPhase::Synthesize,
        "assemble" => SessionPhase::Assemble,
        "finalize" => SessionPhase::Finalize,
        "supervisor_plan" => SessionPhase::SupervisorPlan,
        "supervisor_delegate" => SessionPhase::SupervisorDelegate,
        "supervisor_synthesize" => SessionPhase::SupervisorSynthesize,
        "supervisor_finalize" => SessionPhase::SupervisorFinalize,
        _ => return None,
    })
}

#[cfg(test)]
#[path = "../tests/inline/research_progress_tests.rs"]
mod tests;
