//! Progress stages of the existing report pipeline.
//!
//! A Report run keeps its own events. [`report_stage_events`] reads the stage
//! a single event belongs to, and `ReportStageObserver` turns that into a run
//! that only moves forward: the pipeline goes back to search for gap-fill
//! after its analysis, and the card must not.
//!
//! Depends on [`crate::session`] for the events and [`crate::run_manifest`]
//! for the pipeline steps.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::recipe::events::{RecipeEvent, StageState};
use crate::recipe::web::RefusedCount;
use crate::run_manifest::{RunStep, StepStatus};
use crate::session::{
    SessionEvent, SessionObserver, SessionPhase, SynthesisEvent, SynthesizeOutcome,
};

/// The stages of a Report run, in order:
///
/// - Plan: splitting the topic into queries, and the plan review;
/// - Search: all web and local gathering, gap-fill included;
/// - Analyse: the corpus analysis;
/// - Write: synthesis and critique;
/// - Check: verification and writing the files.
pub const REPORT_STAGES: &[&str] = &["Plan", "Search", "Analyse", "Write", "Check"];

const PLAN: usize = 0;
const SEARCH: usize = 1;
const ANALYSE: usize = 2;
const WRITE: usize = 3;
const CHECK: usize = 4;

/// The line of a finished report: "20 findings from 145 sources".
///
/// # Arguments
/// * `findings` - the findings that the report lists.
/// * `sources` - its sources.
#[must_use]
pub fn summary_line(findings: usize, sources: usize) -> String {
    let sources = match sources {
        1 => "1 source".to_string(),
        n => format!("{n} sources"),
    };
    match findings {
        0 => format!("Report from {sources}"),
        1 => format!("1 finding from {sources}"),
        n => format!("{n} findings from {sources}"),
    }
}

/// The stage a pipeline step belongs to.
const fn stage_of_step(step: RunStep) -> usize {
    match step {
        RunStep::Decompose | RunStep::ChapterPartition | RunStep::SupervisorPlan => PLAN,
        RunStep::WidthSweep | RunStep::GapFetch | RunStep::SupervisorDelegate => SEARCH,
        RunStep::ContradictionGraph
        | RunStep::LociAnalysis
        | RunStep::DepthInvestigation
        | RunStep::CrossLocusReconcile
        | RunStep::SourceTensions
        | RunStep::CorpusCritic
        | RunStep::EvidenceDigest
        | RunStep::TripleDraft => ANALYSE,
        RunStep::Synthesize
        | RunStep::Critics
        | RunStep::Patcher
        | RunStep::SupervisorSynthesize => WRITE,
        RunStep::CiteCheck
        | RunStep::Polish
        | RunStep::ReadabilityAudit
        | RunStep::SupervisorFinalize => CHECK,
    }
}

/// The step named `name` in a [`SessionEvent::RunStep`], or `None` for the
/// diagnostics that use the same event without being a pipeline step.
fn parse_step(name: &str) -> Option<RunStep> {
    serde_json::from_value(serde_json::Value::from(name)).ok()
}

/// What `event`, on its own, says about a Report run's stages.
///
/// Most events say nothing. The result can name a stage the run has already
/// left; the session drops those.
///
/// The web phase opens with the query decomposition, so it is the first
/// planned or searched query that starts Search, not the phase itself. Pages
/// given with `--from-url` are read to find the topic, so they belong to Plan.
/// The iterative engine sends critic, verifier and synthesis results from
/// inside its search loop, so those events do not mark a stage; the pipeline's
/// own critique and verification are read from their steps.
#[must_use]
pub fn report_stage_events(event: &SessionEvent) -> Vec<RecipeEvent> {
    let running = |index| vec![RecipeEvent::stage(index, StageState::Running, "")];
    match event {
        SessionEvent::Phase { phase } => match phase {
            SessionPhase::Setup => vec![
                RecipeEvent::Stages {
                    labels: REPORT_STAGES.iter().map(ToString::to_string).collect(),
                },
                RecipeEvent::stage(PLAN, StageState::Running, ""),
            ],
            SessionPhase::Web | SessionPhase::Local => Vec::new(),
            SessionPhase::SupervisorPlan => running(PLAN),
            SessionPhase::Specs | SessionPhase::SupervisorDelegate => running(SEARCH),
            SessionPhase::Synthesize | SessionPhase::SupervisorSynthesize => running(WRITE),
            SessionPhase::Assemble | SessionPhase::Finalize | SessionPhase::SupervisorFinalize => {
                running(CHECK)
            }
        },
        SessionEvent::RunStep { step, status, .. } => {
            if step == "gather" && status == "resumed" {
                let note = "taken from the stopped run";
                return vec![
                    RecipeEvent::stage(PLAN, StageState::Skipped, note),
                    RecipeEvent::stage(SEARCH, StageState::Skipped, note),
                ];
            }
            if status != StepStatus::InProgress.as_str() {
                return Vec::new();
            }
            parse_step(step).map_or_else(Vec::new, |step| running(stage_of_step(step)))
        }
        SessionEvent::QueriesDecomposed { .. }
        | SessionEvent::PlanUpdated { .. }
        | SessionEvent::WebQuerySearched { .. }
        | SessionEvent::WebSearchFailed { .. }
        | SessionEvent::LocalCaptured { .. }
        | SessionEvent::SpecCaptured { .. } => running(SEARCH),
        SessionEvent::SupervisorMerged { .. } => running(ANALYSE),
        SessionEvent::Synthesis(SynthesisEvent::SynthesizeResult { outcome, .. }) => {
            match outcome {
                SynthesizeOutcome::NoLlm => vec![RecipeEvent::stage(
                    WRITE,
                    StageState::Skipped,
                    "no model selected",
                )],
                SynthesizeOutcome::Llm
                | SynthesizeOutcome::FallbackEmpty
                | SynthesizeOutcome::FallbackError => Vec::new(),
            }
        }
        SessionEvent::Done { .. } => vec![RecipeEvent::stage(CHECK, StageState::Done, "")],
        SessionEvent::Synthesis(
            SynthesisEvent::SynthesisAudit { .. }
            | SynthesisEvent::CriticResult { .. }
            | SynthesisEvent::SurgicalPatch { .. }
            | SynthesisEvent::CiteCheck { .. }
            | SynthesisEvent::Polish { .. }
            | SynthesisEvent::ReadabilityAudit { .. }
            | SynthesisEvent::Evaluation { .. },
        )
        | SessionEvent::WebCaptured { .. }
        | SessionEvent::FromUrlBodyPreview { .. }
        | SessionEvent::FromFileBodyPreview { .. }
        | SessionEvent::WebFetchFailed { .. }
        | SessionEvent::WebPageRefused { .. }
        | SessionEvent::WebSourceExcluded { .. }
        | SessionEvent::SourceFailed { .. }
        | SessionEvent::NeedsClarification { .. }
        | SessionEvent::SubQuestionStatusChanged { .. }
        | SessionEvent::VerificationResult { .. }
        | SessionEvent::IterationCompleted { .. }
        | SessionEvent::FollowUpQueries { .. }
        | SessionEvent::Analysis(..)
        | SessionEvent::TierDone { .. }
        | SessionEvent::SupervisorPlanUpdated { .. }
        | SessionEvent::CompetitiveEntities { .. }
        | SessionEvent::ResearcherSpawned { .. }
        | SessionEvent::ResearcherProgress { .. }
        | SessionEvent::ResearcherNote { .. }
        | SessionEvent::ResearcherCompleted { .. }
        | SessionEvent::ConfigSnapshot { .. }
        | SessionEvent::Recipe(..) => Vec::new(),
    }
}

/// The stages of one run so far.
struct Progress {
    states: Vec<StageState>,
    /// The highest stage reached; `None` until the stages are announced.
    current: Option<usize>,
    /// The run has ended: a worker it left behind changes nothing more.
    ended: bool,
    /// The pages that the rules of their sites closed.
    refused: RefusedCount,
}

impl Progress {
    /// Set stage `index` and return the event that says so.
    fn set(&mut self, index: usize, state: StageState, note: &str) -> RecipeEvent {
        if let Some(slot) = self.states.get_mut(index) {
            *slot = state;
        }
        RecipeEvent::stage(index, state, note)
    }

    /// The state of stage `index`.
    fn state(&self, index: usize) -> Option<StageState> {
        self.states.get(index).copied()
    }

    /// End the stages in `range`: the running one is done, and one the run
    /// passed without starting was skipped.
    fn close(&mut self, range: std::ops::Range<usize>) -> Vec<RecipeEvent> {
        range
            .filter_map(|index| {
                let end = match self.state(index)? {
                    StageState::Running => StageState::Done,
                    StageState::Waiting => StageState::Skipped,
                    StageState::Done | StageState::Skipped | StageState::Failed => return None,
                };
                Some(self.set(index, end, ""))
            })
            .collect()
    }

    /// The events to send for `event`: none when it repeats the current stage
    /// or goes back, and the end of the stages before it when it moves on.
    fn advance(&mut self, event: RecipeEvent) -> Vec<RecipeEvent> {
        if self.ended {
            return Vec::new();
        }
        let RecipeEvent::Stage {
            index, state, note, ..
        } = event
        else {
            return vec![event];
        };
        let from = self.current.unwrap_or(0);
        let Some(known) = self.state(index) else {
            return Vec::new();
        };
        if index < from || known == state || known.is_finished() {
            return Vec::new();
        }
        let mut out = self.close(from..index);
        self.current = Some(index);
        out.push(self.set(index, state, &note));
        out
    }

    /// End the run. After a failure the current stage is marked failed with
    /// `failure` as its note, and the later ones stay waiting.
    fn end(&mut self, failure: Option<&str>) -> Vec<RecipeEvent> {
        let Some(current) = self.current.filter(|_| !self.ended) else {
            return Vec::new();
        };
        self.ended = true;
        let stages = self.states.len();
        match failure {
            None => self.close(current..stages),
            // Between two stages the current one has already ended; the run
            // then failed in the one it was about to start.
            Some(note) => (current..stages)
                .find(|index| self.state(*index).is_some_and(|s| !s.is_finished()))
                .map(|index| self.set(index, StageState::Failed, note))
                .into_iter()
                .collect(),
        }
    }
}

/// Forwards a Report run's events unchanged and adds its stage changes, each
/// after the event that caused it.
pub(crate) struct ReportStageObserver {
    inner: Arc<dyn SessionObserver>,
    progress: Mutex<Progress>,
}

impl ReportStageObserver {
    /// Watch a run that reports to `inner`.
    pub(crate) fn new(inner: Arc<dyn SessionObserver>) -> Self {
        Self {
            inner,
            progress: Mutex::new(Progress {
                states: vec![StageState::Waiting; REPORT_STAGES.len()],
                current: None,
                ended: false,
                refused: RefusedCount::default(),
            }),
        }
    }

    /// Report the run's end, so that no stage is left running.
    ///
    /// # Arguments
    /// * `failure` - why the run stopped, or `None` when it finished.
    pub(crate) fn end(&self, failure: Option<&str>) {
        let mut progress = self.lock();
        let mut events = progress.end(failure);
        if failure.is_some() && !events.is_empty() {
            events.push(RecipeEvent::Now {
                text: String::new(),
                waiting: false,
            });
        }
        self.send(events);
    }

    fn lock(&self) -> MutexGuard<'_, Progress> {
        self.progress.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Send `events`. Called with the progress locked: gathering reports from
    /// several tasks, and the stage changes must arrive in the order made.
    fn send(&self, events: Vec<RecipeEvent>) {
        for event in events {
            self.inner.on_event(SessionEvent::Recipe(event));
        }
    }
}

impl SessionObserver for ReportStageObserver {
    fn on_event(&self, event: SessionEvent) {
        let changes = report_stage_events(&event);
        let tally = if let SessionEvent::WebPageRefused { url, kind, .. } = &event {
            let mut progress = self.lock();
            let open = !progress.ended;
            open.then(|| progress.refused.add(url, *kind)).flatten()
        } else {
            None
        };
        self.inner.on_event(event);
        if let Some((label, count)) = tally {
            let label = label.to_string();
            self.send(vec![RecipeEvent::Tally { label, count }]);
        }
        if changes.is_empty() {
            return;
        }
        let mut progress = self.lock();
        for change in changes {
            let events = progress.advance(change);
            self.send(events);
        }
    }
}
