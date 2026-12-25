//! Running a recipe: what every run of one gets, and how it ends.
//!
//! The session prepares a `RecipeContext` and hands it to `run_recipe`,
//! which picks the pipeline by the research type. `RecipeContext::finish`
//! closes a run the same way for every type.
//!
//! Depends on [`crate::manager`] for the item's files and [`crate::session`]
//! for the outcome.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Utc};

use crate::document::AssembledDocument;
use crate::io::ResearchIo;
use crate::item::ResearchItem;
use crate::manager::{ResearchError, ResearchManager};
use crate::recipe::depth_plan::MAX_ALTERNATIVES;
use crate::recipe::events::{RecipeEvent, StageState};
use crate::recipe::kind::ResearchKind;
use crate::recipe::model::{RecipeError, RecipeModel};
use crate::recipe::setup::{RecipeGate, RecipePlan};
use crate::recipe::track::{MAX_DETAILS, ReportOnDisk};
use crate::run_config::Depth;
use crate::search_budget::SearchBudget;
use crate::session::{
    MediaCounts, RunOutcome, SessionConfig, SessionEvent, SessionObserver, SessionPhase,
};
use crate::web_gatherer::WebGatherer;

/// Everything a recipe run works with.
pub(crate) struct RecipeContext<'a> {
    /// The item's files.
    pub(crate) manager: &'a ResearchManager,
    /// The run's settings.
    pub(crate) config: &'a SessionConfig,
    /// The item, open and in progress. A recipe adds its sources and queries
    /// and writes it.
    pub(crate) item: ResearchItem,
    /// The finished report that the run turns into a tracker, when it does.
    pub(crate) report: Option<ReportOnDisk>,
    /// The gatherer with the run's settings, search limit, query cache and page
    /// memo. It has no vault, which would answer in place of the search, and no
    /// summarizer, which would leave no page text to quote.
    pub(crate) web: WebGatherer,
    /// The searches made so far, over all of the run.
    pub(crate) searches: Arc<SearchBudget>,
    /// The model, with the run's cancel handle.
    pub(crate) model: RecipeModel,
    /// Reviews the plan. `None` when nobody is there or `--no-review` is given.
    pub(crate) gate: Option<Arc<dyn RecipeGate>>,
    /// Receives the progress.
    pub(crate) observer: Arc<dyn SessionObserver>,
    /// When the run started, which `--age` counts back from too.
    pub(crate) started: DateTime<Utc>,
}

/// What a recipe did, for [`RecipeContext::finish`].
pub(crate) struct RecipeDone {
    /// The written report.
    pub(crate) document: AssembledDocument,
    /// The item as written, with its sources and queries.
    pub(crate) item: ResearchItem,
    /// Pages read.
    pub(crate) pages: usize,
    /// Pages found and not used.
    pub(crate) excluded: usize,
    /// Pages left out by `--age`.
    pub(crate) outside: usize,
    /// What the run found, in one sentence.
    pub(crate) headline: String,
    /// The line of the finished card; `None` for the headline.
    pub(crate) line: Option<String>,
    /// The file to open first, by name; `None` for the report.
    pub(crate) open: Option<String>,
    /// [`RunOutcome::recipe_file`].
    pub(crate) file: Option<PathBuf>,
}

/// How much work a comparison or tracker run did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecipeWork {
    /// Times the model was asked.
    pub asks: usize,
    /// Web searches made.
    pub searches: usize,
    /// Different pages read.
    pub pages: usize,
}

/// Why a run could not work from all of `plan`, or `None` when it can.
///
/// It asks the checks the runs themselves make, so that a review can refuse a
/// list before the run does. A list a run would cut to its limit is refused
/// too: the reviewer is there to choose what to leave out.
///
/// # Arguments
/// * `plan` - the plan as reviewed, of the run's type.
///
/// # Returns
/// The reason, which reads on from "this list cannot be used: ".
#[must_use]
pub fn plan_problem(plan: &RecipePlan) -> Option<String> {
    let mut left_out = Vec::new();
    let (checked, limit) = match plan.kind {
        ResearchKind::Compare => (
            super::compare::run::usable(plan.clone(), "", &mut left_out),
            format!("{MAX_ALTERNATIVES} alternatives"),
        ),
        ResearchKind::Track => (
            super::track::usable(plan.clone(), "", &mut left_out),
            format!("{MAX_DETAILS} details"),
        ),
        ResearchKind::Report => return Some("a report has no list to agree on".to_string()),
    };
    match checked {
        Ok(_) if left_out.is_empty() => None,
        Ok(_) => Some(format!("it has more than {limit}")),
        Err(RecipeError::Plan { reason, .. }) => Some(reason),
        Err(other) => Some(other.to_string()),
    }
}

/// Run the recipe of `ctx`'s research type.
///
/// # Errors
/// [`ResearchError::Cancelled`] when the run is stopped,
/// [`ResearchError::Recipe`] with the reason when it cannot finish,
/// and [`ResearchError::Io`] when a file cannot be read or written. A report has
/// no recipe: the session runs it, and it is refused here.
pub(crate) async fn run_recipe(ctx: &RecipeContext<'_>) -> Result<RunOutcome, ResearchError> {
    match ctx.config.recipe.kind {
        ResearchKind::Compare => super::compare::run::run(ctx).await,
        ResearchKind::Track => super::track::run::run(ctx).await,
        ResearchKind::Report => Err(ResearchError::Recipe(
            "a report does not run as a recipe".to_string(),
        )),
    }
}

impl RecipeContext<'_> {
    /// Say `detail` about `step` in the run's log and events and on its card:
    /// something that was asked for or found is not used. The stages must have
    /// been named, which clears the card.
    pub(crate) fn note(&self, step: &str, detail: &str) {
        let payload = serde_json::json!({ "detail": detail });
        self.web.log_event(&step.replace(' ', "_"), &payload);
        self.observer.on_event(SessionEvent::RunStep {
            step: step.to_string(),
            status: "not used".to_string(),
            detail: Some(detail.to_string()),
        });
        Card::new(self.observer.clone()).notes(&[detail.to_string()]);
    }

    /// The `research/` folder.
    pub(crate) fn root(&self) -> &Path {
        self.manager.root()
    }

    /// The depth of the run.
    pub(crate) fn depth(&self) -> Depth {
        self.config.analysis.depth.unwrap_or(Depth::Standard)
    }

    /// The run enters `phase`.
    pub(crate) fn phase(&self, phase: SessionPhase) {
        self.observer.on_event(SessionEvent::Phase { phase });
    }

    /// Mark the written item complete, and say what the run found.
    pub(crate) async fn finish(&self, done: RecipeDone) -> Result<RunOutcome, ResearchError> {
        let name = &self.item.name;
        self.manager.complete_gathering(name.as_str()).await?;
        let media = MediaCounts::of(&done.item.sources);
        self.observer.on_event(SessionEvent::Done {
            total_sources: done.item.sources.len(),
            pdf_count: media.pdf,
            youtube_count: media.youtube,
            excluded_count: done.excluded,
        });
        let file = match done.open {
            Some(file) => Some(file),
            None => {
                let report = ResearchIo::find_research_md(self.root(), name).await?;
                report.file_name().map(|f| f.to_string_lossy().into_owned())
            }
        };
        let card = Card::new(self.observer.clone());
        card.send(RecipeEvent::Result {
            headline: done.line.unwrap_or_else(|| done.headline.clone()),
            open: file,
        });
        Ok(RunOutcome {
            research_name: name.to_string(),
            sources: done.item.sources,
            document: done.document,
            web_queries: done.item.queries,
            pdf_count: media.pdf,
            youtube_count: media.youtube,
            excluded_count: done.excluded,
            outside_window: done.outside,
            provider_tool_calls: Vec::new(),
            headline: Some(done.headline),
            work: Some(RecipeWork {
                asks: self.model.calls(),
                searches: self.searches.used(),
                pages: done.pages,
            }),
            recipe_file: done.file,
        })
    }
}

/// Sends a recipe's progress to the card.
#[derive(Clone)]
pub(crate) struct Card {
    observer: Arc<dyn SessionObserver>,
}

impl Card {
    /// The card behind `observer`.
    pub(crate) fn new(observer: Arc<dyn SessionObserver>) -> Self {
        Self { observer }
    }

    /// Send `event`.
    pub(crate) fn send(&self, event: RecipeEvent) {
        self.observer.on_event(SessionEvent::Recipe(event));
    }

    /// Name the stages. Comes before anything else.
    pub(crate) fn stages(&self, labels: &[&str]) {
        let labels = labels.iter().map(ToString::to_string).collect();
        self.send(RecipeEvent::Stages { labels });
    }

    /// Tell each of `notes`.
    pub(crate) fn notes(&self, notes: &[String]) {
        for text in notes {
            self.send(RecipeEvent::Note { text: text.clone() });
        }
    }

    /// Tell what the run works from: `plan`, in its valid form.
    pub(crate) fn plan(&self, plan: &RecipePlan) {
        let names = plan.alternatives.iter().map(|option| option.name.clone());
        let properties = plan.properties.iter().map(|wanted| wanted.name.clone());
        self.send(RecipeEvent::Plan {
            item_kind: plan.item_kind.clone(),
            alternatives: names.collect(),
            properties: properties.collect(),
        });
    }

    /// The run waits for the model to do `text`, or for nothing when it is empty.
    pub(crate) fn waits_for(&self, text: &str) {
        self.send(RecipeEvent::Now {
            text: text.to_string(),
            waiting: !text.is_empty(),
        });
    }

    /// Stage `index` starts.
    pub(crate) fn start(&self, index: usize) {
        self.send(RecipeEvent::stage(index, StageState::Running, ""));
    }

    /// Stage `index` is finished.
    pub(crate) fn done(&self, index: usize) {
        self.send(RecipeEvent::stage(index, StageState::Done, ""));
    }

    /// Stage `index` is not needed, because of `why`.
    pub(crate) fn skip(&self, index: usize, why: &str) {
        self.send(RecipeEvent::stage(index, StageState::Skipped, why));
    }

    /// Stage `index` runs, with `done` of `total` pieces of work finished.
    pub(crate) fn count(&self, index: usize, done: usize, total: usize) {
        self.send(RecipeEvent::Stage {
            index,
            state: StageState::Running,
            done,
            total,
            note: String::new(),
        });
    }

    /// The total called `label` is now `count`.
    pub(crate) fn tally(&self, label: &str, count: usize) {
        let label = label.to_string();
        self.send(RecipeEvent::Tally { label, count });
    }
}
