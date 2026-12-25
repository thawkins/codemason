//! The searches a tracker makes for new and changed items.
//!
//! The model suggests them. Code cleans them, and fills them up to the depth's
//! number from the topic and the plan, so that a run without a usable
//! suggestion still searches.
//!
//! Depends on [`crate::recipe::web`] for how a search is written.

use std::collections::HashSet;

use crate::recipe::evidence::{VALUE_CHARS, fenced};
use crate::recipe::model::{REPLY_RULES, RecipeError, RecipeModel};
use crate::recipe::setup::RecipePlan;
use crate::recipe::web::query;

/// What the searches built by code look for, after the topic.
const LOOK_FOR: &[&str] = &[
    "news",
    "latest",
    "announced",
    "released",
    "update",
    "changes",
    "withdrawn",
    "discontinued",
    "replaced",
    "launch",
    "this week",
    "this month",
    "new",
    "announcement",
    "release notes",
    "changelog",
    "ended",
    "upcoming",
    "review",
];

/// The searches to run: the model's, then those built by code, `limit` in all.
///
/// # Errors
/// [`RecipeError::Cancelled`] when the run is stopped. An ask that fails in
/// another way leaves the searches to code.
pub(super) async fn plan_queries(
    model: &RecipeModel,
    topic: &str,
    plan: &RecipePlan,
    limit: usize,
) -> Result<Vec<String>, RecipeError> {
    let details: Vec<&str> = plan.properties.iter().map(|d| d.name.as_str()).collect();
    let system = format!("You write web search queries. {REPLY_RULES}");
    let prompt = format!(
        "Write up to {limit} different web search queries that find recent pages about the \
         items of this tracker: news of new ones, of changes to them, and of ones that ended or \
         were withdrawn. Do not put a date in a query.\n\
         Reply with a JSON list of strings.\n\nThe tracker:\n{}",
        fenced(&format!(
            "Topic: {topic}\nAn item is: {}\nDetails recorded: {}",
            plan.item_kind,
            details.join(", ")
        )),
    );
    let asked = model.ask_json("planning the searches", &system, &prompt);
    let suggested: Vec<String> = match asked.await {
        Ok(queries) => queries,
        Err(RecipeError::Cancelled) => return Err(RecipeError::Cancelled),
        Err(e) => {
            tracing::warn!(error = %e, "research: the searches are built from the topic");
            Vec::new()
        }
    };
    let built = std::iter::once(query(&[topic, &plan.item_kind]))
        .chain(details.iter().map(|detail| query(&[topic, detail])))
        .chain(LOOK_FOR.iter().map(|words| query(&[topic, words])));
    let mut seen = HashSet::new();
    Ok(suggested
        .iter()
        .map(|suggested| query(&[suggested]))
        .chain(built)
        .map(|text| text.chars().take(VALUE_CHARS).collect::<String>())
        .filter(|text| !text.is_empty() && seen.insert(text.to_lowercase()))
        .take(limit)
        .collect())
}
