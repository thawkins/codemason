//! Runs of a type with a recipe: preparing what the recipe works with.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use futures::FutureExt;

use super::{
    ResearchSession, Result, RunOutcome, RunState, SessionConfig, SessionObserver,
    apply_run_web_settings,
};
use crate::item::truncate_title;
use crate::recipe::RecipeError;
use crate::recipe::run::{RecipeContext, run_recipe};
use crate::recipe::track::ReportOnDisk;
use crate::search_budget::{SearchBudget, SharedQueryCache};
use crate::web_gatherer::PageMemo;

impl ResearchSession {
    /// Open the item and run its recipe.
    ///
    /// # Arguments
    /// * `name_str` - the raw research name.
    /// * `config` - the run configuration, whose recipe is not a report.
    /// * `state` - supplies the name, title, topic and age window.
    /// * `started` - when the run started.
    /// * `observer` - receives the progress.
    ///
    /// # Errors
    /// A session without a model or without web tools is refused before any
    /// search and before a file is written. Otherwise the errors of
    /// [`run_recipe`].
    pub(super) async fn run_recipe_type(
        &self,
        name_str: &str,
        config: &SessionConfig,
        mut state: RunState,
        started: DateTime<Utc>,
        observer: Arc<dyn SessionObserver>,
    ) -> Result<RunOutcome> {
        let model = self.recipe_model(observer.clone())?;
        let web = self.web().ok_or(RecipeError::NoWeb)?;
        self.ensure_provider_available()?;

        let searches = Arc::new(SearchBudget::new(config.web.max_search_calls));
        let pdf = config.allow_pdf_web_sources();
        let web = apply_run_web_settings(web, config, state.age_window, pdf)
            .with_search_budget(searches.clone())
            .with_query_cache(Arc::new(SharedQueryCache::new()))
            .with_page_memo(Arc::new(PageMemo::default()));

        // Before the item is opened, which gives it the type of this run.
        let report = ReportOnDisk::find(&self.manager, &state.name, config.recipe.kind).await?;
        let (mut item, _, before) = self.open_research_item(name_str, config, &state).await?;
        Self::apply_item_topic_fallback(config, &mut state, &item);
        item.topic.clone_from(&state.topic);
        if item.title.trim().is_empty() {
            item.set_title(truncate_title(&state.topic));
        }
        if config.invocation.is_some() {
            item.invocation.clone_from(&config.invocation);
        }
        item.model.clone_from(&self.model);
        item.open_access_recovery = config.resilience.open_access_recovery;
        item.url_cloak = config.output.url_cloak;
        if report.is_some() {
            // A tracker has one form, whatever the report's was.
            item.output_format = None;
        }

        let gate = self.recipe_gate().filter(|_| !config.recipe.no_review);
        let ctx = RecipeContext {
            manager: &self.manager,
            config,
            item,
            report,
            web,
            searches,
            model,
            gate,
            observer: observer.clone(),
            started,
        };
        // Boxed: the compiler cannot see through the recipe's nested streams
        // that the future of the whole session is `Send`.
        let outcome = run_recipe(&ctx).boxed().await;
        if let Some(before) = before
            && let Err(e) = self
                .manager
                .settle_superseded(&ctx.item.name, &before)
                .await
        {
            tracing::warn!(error = %e, "research: could not settle the earlier report");
        }
        let mut outcome = outcome?;
        outcome.provider_tool_calls = self.report_provider_stats(&observer);
        Ok(outcome)
    }
}
