//! Running a recipe: what every run of one gets, and how it ends.
//!
//! The session prepares a `RecipeContext` and hands it to `run_recipe`,
//! which picks the pipeline by the research type. `RecipeContext::finish`
//! closes a run the same way for every type.
//!
//! Depends on [`crate::manager`] for the item's files and [`crate::session`]
//! for the outcome.

use std::path::Path;
use std::sync::Arc;

use crate::document::AssembledDocument;
use crate::io::ResearchIo;
use crate::item::ResearchItem;
use crate::manager::{ResearchError, ResearchManager};
use crate::recipe::events::{RecipeEvent, StageState};
use crate::recipe::kind::ResearchKind;
use crate::recipe::model::RecipeModel;
use crate::recipe::setup::RecipeGate;
use crate::run_config::Depth;
use crate::search_budget::SearchBudget;
use crate::session::{MediaCounts, RunOutcome, SessionConfig, SessionEvent, SessionObserver};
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

/// Run the recipe of `ctx`'s research type.
///
/// # Errors
/// [`ResearchError::Cancelled`] when the run is stopped,
/// [`ResearchError::Recipe`] with the reason when it cannot finish,
/// [`ResearchError::Io`] when a file cannot be read or written, and
/// [`ResearchError::TypeNotAvailable`] for a type without a recipe.
pub(crate) async fn run_recipe(ctx: &RecipeContext<'_>) -> Result<RunOutcome, ResearchError> {
    match ctx.config.recipe.kind {
        ResearchKind::Compare => super::compare::run::run(ctx).await,
        kind @ (ResearchKind::Report | ResearchKind::Track) => {
            Err(ResearchError::TypeNotAvailable(kind))
        }
    }
}

impl RecipeContext<'_> {
    /// The `research/` folder.
    pub(crate) fn root(&self) -> &Path {
        self.manager.root()
    }

    /// The depth of the run.
    pub(crate) fn depth(&self) -> Depth {
        self.config.analysis.depth.unwrap_or(Depth::Standard)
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
        let report = ResearchIo::find_research_md(self.root(), name).await?;
        let file = report.file_name().map(|f| f.to_string_lossy().into_owned());
        let card = Card::new(self.observer.clone());
        card.send(RecipeEvent::Result {
            headline: done.headline.clone(),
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
