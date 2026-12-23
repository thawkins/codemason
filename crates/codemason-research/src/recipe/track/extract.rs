//! Reading the items a page reports, each with quotes that are in the page.
//!
//! The model reads the page. Code checks every quote and keeps only what one
//! backs, so a value, an item or an end that the page does not state is dropped
//! and counted.
//!
//! Depends on [`crate::recipe::evidence`] for the quote check.

use std::collections::BTreeMap;

use futures::{StreamExt, stream};
use serde::Deserialize;
use serde_json::Value;

use super::{Found, TrackItem};
use crate::extract::{EXTRACT_CONCURRENCY, SOURCE_CHARS};
use crate::recipe::compare::cells::{quote_holds_value, says_nothing};
use crate::recipe::evidence::{Evidence, clean_name, clean_value, fenced, fenced_page, same_value};
use crate::recipe::markdown::{page_text, put};
use crate::recipe::model::{REPLY_RULES, RecipeError, RecipeModel, index};
use crate::recipe::setup::RecipePlan;
use crate::recipe::web::page_label;
use crate::source::Source;

/// The most earlier items a prompt lists.
const LISTED_ITEMS: usize = 60;

/// Something the model read from a page that no quote there backs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Unquoted {
    /// The item, as the model names it.
    pub(super) item: String,
    /// What was dropped: "the item", "the end", or a detail and its value.
    pub(super) what: String,
    /// The page's URL.
    pub(super) url: String,
}

/// What pages report.
#[derive(Debug, Default)]
pub(super) struct Reading {
    /// The items, in the order of the pages.
    pub(super) found: Vec<Found>,
    /// What was dropped for want of a quote.
    pub(super) unquoted: Vec<Unquoted>,
    /// The sites of pages the model could not read.
    pub(super) skipped: Vec<String>,
}

/// One item as the model reads it. All but the title is loose, so that an odd
/// value does not cost the whole page.
#[derive(Deserialize)]
struct Reported {
    title: String,
    #[serde(default)]
    same_as: Value,
    #[serde(default)]
    quote: Value,
    #[serde(default)]
    details: Value,
    #[serde(default)]
    ended: Value,
}

/// Reads pages for one tracker run.
#[derive(Clone, Copy)]
pub(super) struct Reader<'a> {
    pub(super) model: &'a RecipeModel,
    pub(super) topic: &'a str,
    pub(super) plan: &'a RecipePlan,
}

impl Reader<'_> {
    /// The items that `pages` report, a few pages at a time.
    ///
    /// # Arguments
    /// * `earlier` - the items of the last snapshot.
    /// * `progress` - called after each page with how many are done.
    ///
    /// # Errors
    /// [`RecipeError::Cancelled`] when the run is stopped, and the error of the
    /// first page when the model can read none of them.
    pub(super) async fn read_pages(
        &self,
        pages: &[Source],
        earlier: &[TrackItem],
        progress: impl Fn(usize),
    ) -> Result<Reading, RecipeError> {
        let mut asks = Vec::new();
        for page in pages {
            asks.push(async move {
                let listed = to_list(earlier, page);
                (page, self.read(page, &listed, None).await)
            });
        }
        let mut asks = stream::iter(asks).buffered(EXTRACT_CONCURRENCY);
        let mut all = Reading::default();
        let (mut done, mut failed, mut first_error) = (0, 0, None);
        while let Some((page, read)) = asks.next().await {
            match read {
                Ok(read) => {
                    all.found.extend(read.found);
                    all.unquoted.extend(read.unquoted);
                }
                Err(RecipeError::Cancelled) => return Err(RecipeError::Cancelled),
                Err(e) => {
                    tracing::warn!(error = %e, "research: a page is left out of the tracker");
                    let site = page_label(page.path_or_url());
                    if !all.skipped.contains(&site) {
                        all.skipped.push(site);
                    }
                    failed += 1;
                    first_error.get_or_insert(e);
                }
            }
            done += 1;
            progress(done);
        }
        match first_error {
            Some(e) if failed == pages.len() => Err(e),
            _ => Ok(all),
        }
    }

    /// What `page` says about the earlier `item`, and nothing about others.
    ///
    /// # Errors
    /// The errors of [`RecipeModel::ask_json`].
    pub(super) async fn read_about(
        &self,
        page: &Source,
        item: &TrackItem,
    ) -> Result<Reading, RecipeError> {
        let mut read = self.read(page, &[item], Some(item)).await?;
        read.found.retain_mut(|found| {
            let about =
                found.matches.as_ref() == Some(&item.id) || same_value(&found.title, &item.title);
            found.matches = Some(item.id.clone());
            about
        });
        Ok(read)
    }

    /// The checked items of `page`.
    ///
    /// # Arguments
    /// * `listed` - the earlier items the model is shown.
    /// * `only` - the one item to report on, or `None` for all.
    async fn read(
        &self,
        page: &Source,
        listed: &[&TrackItem],
        only: Option<&TrackItem>,
    ) -> Result<Reading, RecipeError> {
        let Some(text) = fenced_page(page) else {
            return Ok(Reading::default());
        };
        let label = page_label(page.path_or_url());
        let waiting_for = match only {
            Some(item) => format!("looking for {} on {label}", clean_name(&item.title)),
            None => format!("reading {label}"),
        };
        let system = format!("You read web pages for a tracker. {REPLY_RULES}");
        let prompt = self.prompt(page, listed, only, &text);
        let reported: Vec<Reported> = self.model.ask_json(&waiting_for, &system, &prompt).await?;
        let mut read = Reading::default();
        for item in &reported {
            self.check(page, item, &mut read);
        }
        Ok(read)
    }

    fn prompt(
        &self,
        page: &Source,
        listed: &[&TrackItem],
        only: Option<&TrackItem>,
        text: &str,
    ) -> String {
        let mut about = format!(
            "Topic: {}\nAn item is: {}\nPage title: {}\nDetails:",
            self.topic,
            self.plan.item_kind,
            clean_value(page.title())
        );
        for (at, detail) in self.plan.properties.iter().enumerate() {
            let look_for = clean_value(&detail.look_for);
            put(
                &mut about,
                format_args!("\n{at}: {} - {look_for}", detail.name),
            );
        }
        if !listed.is_empty() {
            about.push_str("\nEarlier items:");
            for item in listed {
                let (id, title) = (clean_value(&item.id), clean_name(&item.title));
                put(&mut about, format_args!("\n{id}: {title}"));
            }
        }
        let task = if only.is_some() {
            "Read the page at the end for the one earlier item named below. Report it only when \
             the page is about exactly that item, not about another one or another version of \
             it. Reply with [] when the page does not mention it."
        } else {
            "List the items of the tracker below that the page at the end reports. Leave out \
             items of another kind. When an item is one of the earlier items, give the id of \
             that one; another version is another item."
        };
        format!(
            "{task} For each item give the numbered details that the page states for it, in a \
             few words, with numbers written as the page writes them. Every quote is copied word \
             for word from the page: the words that report the item, or that state the detail. \
             Say that an item ended only when the page says that it ended, was withdrawn or was \
             replaced, with the words that say so.\n\
             Reply with a JSON list of objects, or [] when there is none:\n\
             [{{\"title\": \"its name\", \"same_as\": the id of the earlier item or null, \
             \"quote\": \"the words on the page\", \"details\": [{{\"detail\": the detail's \
             number, \"value\": \"the value\", \"quote\": \"the words on the page\"}}], \
             \"ended\": null or {{\"how\": \"ended\", \"withdrawn\" or \"replaced\", \
             \"quote\": \"the words on the page\"}}}}]\n\n\
             The tracker:\n{}\n\nThe page:\n{text}",
            fenced(&about),
        )
    }

    /// Add `item` to `read` with what the quotes of `page` back of it.
    fn check(&self, page: &Source, item: &Reported, read: &mut Reading) {
        let title = clean_name(&item.title);
        if title.is_empty() {
            return;
        }
        let mut leave_out = |what: String| {
            read.unquoted.push(Unquoted {
                item: title.clone(),
                what,
                url: page.path_or_url().to_string(),
            });
        };
        let claims_end = !matches!(item.ended, Value::Null | Value::Bool(false));
        let evidence = if claims_end {
            let quote = text(&item.ended["quote"]);
            Evidence::from_page(page, how_ended(&item.ended["how"]), &quote)
        } else {
            Evidence::from_page(page, &title, &text(&item.quote))
        };
        // An end that no quote backs is not a sign of life either.
        let Some(evidence) = evidence else {
            leave_out(if claims_end { "the end" } else { "the item" }.to_string());
            return;
        };
        let mut details = BTreeMap::new();
        for detail in item.details.as_array().into_iter().flatten() {
            let Some(property) =
                index(&detail["detail"]).and_then(|at| self.plan.properties.get(at))
            else {
                continue;
            };
            let value = text(&detail["value"]);
            if says_nothing(&value) || details.contains_key(&property.name) {
                continue;
            }
            let stated = Evidence::from_page(page, &value, &text(&detail["quote"]))
                .filter(|stated| quote_holds_value(page, stated));
            match stated {
                Some(stated) => {
                    details.insert(property.name.clone(), stated);
                }
                None => leave_out(format!("{}: {}", property.name, clean_value(&value))),
            }
        }
        read.found.push(Found {
            title,
            matches: item.same_as.as_str().map(|id| id.trim().to_string()),
            details,
            ended: claims_end,
            evidence,
        });
    }
}

/// How an item ended, in one of three words.
fn how_ended(how: &Value) -> &'static str {
    match how.as_str().map(str::to_lowercase).as_deref() {
        Some("withdrawn") => "withdrawn",
        Some("replaced") => "replaced",
        _ => "ended",
    }
}

/// A text or a number as text, and nothing for anything else.
fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => String::new(),
    }
}

/// The items of `earlier` to list for `page`, at most [`LISTED_ITEMS`]: first
/// those whose title has the most of its words on the page, then live ones,
/// then those confirmed last.
fn to_list<'a>(earlier: &'a [TrackItem], page: &Source) -> Vec<&'a TrackItem> {
    let mut listed: Vec<&TrackItem> = earlier.iter().collect();
    if listed.len() > LISTED_ITEMS {
        let shown = page.body().unwrap_or_default().chars().take(SOURCE_CHARS);
        let shown = format!("{} {}", page.title(), shown.collect::<String>()).to_lowercase();
        listed.sort_by_cached_key(|item| {
            let title = item.title.to_lowercase();
            let words = title.split_whitespace().count().max(1);
            let there = title.split_whitespace().filter(|w| shown.contains(w));
            let share = there.count() * 100 / words;
            std::cmp::Reverse((share, !item.ended, item.last_confirmed.clone()))
        });
        listed.truncate(LISTED_ITEMS);
    }
    listed
}

/// What was dropped for want of a quote, for the CORPA companion.
pub(super) fn unquoted_section(unquoted: &[Unquoted], cloak: bool) -> String {
    let mut out = "## Dropped Values\n\nWhat the model read from a page that no quote there \
                   backs.\n\n"
        .to_string();
    if unquoted.is_empty() {
        out.push_str("_(none)_\n\n");
        return out;
    }
    out.push_str("| Item | Dropped | Page |\n|---|---|---|\n");
    for dropped in unquoted {
        put(
            &mut out,
            format_args!(
                "| {} | {} | {} |\n",
                page_text(&dropped.item, cloak),
                page_text(&dropped.what, cloak),
                page_text(&dropped.url, cloak)
            ),
        );
    }
    out.push('\n');
    out
}

/// Sentences about what [`Reader`] left out.
pub(super) fn reading_notes(unquoted: usize, skipped: &[String]) -> Vec<String> {
    let mut notes = Vec::new();
    match unquoted {
        0 => {}
        1 => notes
            .push("1 statement was dropped, because the page does not hold its quote.".to_string()),
        n => notes.push(format!(
            "{n} statements were dropped, because the pages do not hold their quotes."
        )),
    }
    if !skipped.is_empty() {
        notes.push(format!(
            "The model could not read every page. Pages were skipped on: {}.",
            skipped.join(", ")
        ));
    }
    notes
}
