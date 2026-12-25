//! Reading the items a page reports, each with quotes that are in the page.
//!
//! The model reads the page. Code checks every quote and keeps only what one
//! backs, so a value, an item or an end that the page does not state is dropped
//! and counted.
//!
//! Depends on [`crate::recipe::evidence`] for the quote check.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use futures::{StreamExt, stream};
use serde::Deserialize;
use serde_json::Value;

use super::{Found, TrackItem, parse_day};
use crate::extract::{EXTRACT_CONCURRENCY, SOURCE_CHARS};
use crate::recipe::compare::cells::{Names, quote_holds_value, says_nothing};
use crate::recipe::evidence::{
    Evidence, VALUE_CHARS, clean_name, clean_value, fenced, fenced_page, same_value,
};
use crate::recipe::markdown::{page_text, put};
use crate::recipe::model::{REPLY_RULES, RecipeError, RecipeModel, index};
use crate::recipe::setup::RecipePlan;
use crate::recipe::web::page_label;
use crate::source::Source;
use crate::web_date::{day_named_in, only_later_dates};

/// The most earlier items a prompt lists.
pub(super) const LISTED_ITEMS: usize = 60;

/// What a prompt says about titles that are close.
pub(super) const OTHER_THINGS: &str = "A variant, another version, size or edition is a different \
     thing: \"GPT-5 mini\" is not \"GPT-5\", \"iPhone 17 Pro\" is not \"iPhone 17\", and the \
     April update is not the March update.";

/// Something the model read from a page that does not count: no quote there backs
/// it, or only one about another item, or it is an end still to come.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Unquoted {
    /// The item, as the model names it.
    pub(super) item: String,
    /// What was dropped: "the item", "the end", or a detail and its value.
    pub(super) what: String,
    /// It is an end announced for a later day, which a quote does back.
    pub(super) announced: bool,
    /// The page's URL.
    pub(super) url: String,
}

/// What pages report.
#[derive(Debug, Default)]
pub(super) struct Reading {
    /// The items, in the order of the pages.
    pub(super) found: Vec<Found>,
    /// What was dropped.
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
    /// The items of the last snapshot.
    pub(super) earlier: &'a [TrackItem],
    /// The day of the edition, `YYYY-MM-DD`. An end on a later day is no end.
    pub(super) day: &'a str,
}

impl<'a> Reader<'a> {
    /// The items that `pages` report, a few pages at a time.
    ///
    /// # Arguments
    /// * `progress` - called after each page with how many are done.
    ///
    /// # Errors
    /// [`RecipeError::Cancelled`] when the run is stopped, and the error of the
    /// first page when the model can read none of them.
    pub(super) async fn read_pages(
        &self,
        pages: &[Source],
        progress: impl Fn(usize),
    ) -> Result<Reading, RecipeError> {
        let mut asks = Vec::new();
        for page in pages {
            asks.push(async move {
                let shown = page.body().unwrap_or_default().chars().take(SOURCE_CHARS);
                let shown = format!("{} {}", page.title(), shown.collect::<String>());
                let listed = to_list(self.earlier, &shown);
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
        for at in 0..reported.len() {
            self.check(page, &reported, at, &mut read);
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
            "Topic: {}\nToday: {}\nAn item is: {}\nPage title: {}\nDetails:",
            self.topic,
            self.day,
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
             that one."
        };
        format!(
            "{task} {OTHER_THINGS} When you are not sure that two are the same, they are \
             different. For each item give the numbered details that the page states for it, in a \
             few words, with numbers written as the page writes them. Every quote is copied word \
             for word from the page: the words that report the item, or that state the detail. \
             Say that an item ended only when the page says that it ended, was withdrawn or was \
             replaced, on {} or before. An end on a later day is no end: give it as the detail \
             for the end date, when the list has one. The quote for an end must include the \
             item's own name. When the words that say it do not, join neighbouring sentences of \
             the page, up to {VALUE_CHARS} characters in all. With an end give its \"day\": the \
             day on which the item itself ends, or its month when the page gives no more. A day \
             without a year in the page takes the year that the page means. The day is \"\" when \
             the page gives none for the end itself: other days are not the day of the end. It is \
             \"\" for \"X has been discontinued, with support until 31 December 2027\", for \"X \
             has been replaced by Z, on sale from 15 January 2027\" and for \"The conference on 14 \
             March 2027 has been cancelled\". It is \"2026-12-31\" for \"X runs from 1 April 2022 \
             to 31 December 2026\".\n\
             Reply with a JSON list of objects, or [] when there is none:\n\
             [{{\"title\": \"its name\", \"same_as\": the id of the earlier item or null, \
             \"quote\": \"the words on the page\", \"details\": [{{\"detail\": the detail's \
             number, \"value\": \"the value\", \"quote\": \"the words on the page\"}}], \
             \"ended\": null or {{\"how\": \"ended\", \"withdrawn\" or \"replaced\", \
             \"day\": \"YYYY-MM-DD\", \"YYYY-MM\" or \"\", \
             \"quote\": \"the words on the page\"}}}}]\n\n\
             The tracker:\n{}\n\nThe page:\n{text}",
            self.day,
            fenced(&about),
        )
    }

    /// The earlier item that `item` is: the one with its title, or else the one
    /// the model names, unless that is another version.
    fn earlier_item(&self, item: &Reported) -> Option<&'a TrackItem> {
        let title = clean_name(&item.title);
        let mut earlier = self.earlier.iter();
        let same_title = earlier.find(|known| same_value(&known.title, &title));
        same_title.or_else(|| {
            let id = item.same_as.as_str()?.trim();
            let named = self.earlier.iter().find(|known| known.id == id)?;
            (!named.is_other_version(&title)).then_some(named)
        })
    }

    /// Add the item at `at` of the reply to `read`, with what the quotes of the
    /// page back of it.
    ///
    /// A quote that names another item and not this one backs nothing. Other
    /// items are the earlier ones and the rest of the reply. An end stays for
    /// good, so its quote must name the item, or name none on a page whose title
    /// names this item and no other.
    ///
    /// An end on a day after the edition's is none, whatever the model says: its
    /// page reports the item as live, and [`Found::end_day`] marks it.
    fn check(&self, page: &Source, reply: &[Reported], at: usize, read: &mut Reading) {
        let item = &reply[at];
        let title = clean_name(&item.title);
        if title.is_empty() {
            return;
        }
        let known = self.earlier_item(item);
        let id = known.map(|known| known.id.as_str());
        let rest: Vec<String> = reply
            .iter()
            .filter(|other| id.is_none() || self.earlier_item(other).map(|k| k.id.as_str()) != id)
            .map(|other| clean_name(&other.title))
            .filter(|other| !same_value(other, &title))
            .collect();
        let earlier = self
            .earlier
            .iter()
            .filter(|other| Some(other.id.as_str()) != id);
        let others = earlier.map(|other| other.title.as_str());
        let others = others.chain(rest.iter().map(String::as_str));
        let own = std::iter::once(title.as_str()).chain(known.map(|known| known.title.as_str()));
        let names = Names::new(own.collect(), others);
        let mut leave_out = |what: String, announced: bool| {
            read.unquoted.push(Unquoted {
                item: title.clone(),
                what,
                announced,
                url: page.path_or_url().to_string(),
            });
        };
        let claims_end = claims_end(&item.ended);
        let mut ended = claims_end;
        let mut evidence = if claims_end {
            let quote = text(&item.ended["quote"]);
            let about_it = names.named(page.title()) == (true, false);
            Evidence::from_page(page, how_ended(&item.ended["how"]), &quote).filter(|end| {
                match names.named(&end.quote) {
                    (true, _) => true,
                    (false, true) => false,
                    (false, false) => about_it,
                }
            })
        } else {
            Evidence::from_page(page, &title, &text(&item.quote))
                .filter(|report| !names.only_others_in(&report.quote))
        };
        let mut end_day = None;
        if claims_end
            && let Some(end) = &mut evidence
            && let Some(today) = parse_day(self.day)
        {
            end_day = day_of_end(&item.ended, &end.quote, today);
            if let Some(later) = end_day.filter(|day| *day > today) {
                ended = false;
                end.value.clone_from(&title);
                let what = format!("the end, not before {later}: \"{}\"", end.quote);
                leave_out(what, true);
            }
        }
        // An end that no quote backs is not a sign of life either.
        let Some(evidence) = evidence else {
            let what = if claims_end { "the end" } else { "the item" };
            leave_out(what.to_string(), false);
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
                .filter(|stated| quote_holds_value(page, stated))
                .filter(|stated| !names.only_others_in(&stated.quote));
            match stated {
                Some(stated) => {
                    details.insert(property.name.clone(), stated);
                }
                None => {
                    let what = format!("{}: {}", property.name, clean_value(&value));
                    leave_out(what, false);
                }
            }
        }
        read.found.push(Found {
            title,
            matches: id.map(str::to_string),
            details,
            ended,
            end_day,
            evidence,
        });
    }
}

/// Whether the model says that the item ended. An empty answer, or one that says
/// "none", is no claim.
fn claims_end(ended: &Value) -> bool {
    let denies = |said: &str| {
        let said = said.trim().to_lowercase();
        says_nothing(&said) || ["no", "none", "null", "false", "not ended"].contains(&&*said)
    };
    match ended {
        Value::Null | Value::Number(_) => false,
        Value::Bool(ended) => *ended,
        Value::String(said) => !denies(said),
        Value::Array(list) => list.iter().any(claims_end),
        Value::Object(_) => {
            let (how, quote) = (text(&ended["how"]), text(&ended["quote"]));
            if how.trim().is_empty() {
                !quote.trim().is_empty()
            } else {
                !denies(&how)
            }
        }
    }
}

/// The day of the end that the reply `ended` claims with `quote`, or the first
/// day it can be. `None` when the page gives none for the end itself, which is
/// then over.
///
/// The model tells that day from others in the quote, such as the last day of
/// support. A day that the quote does not name is not believed, and then, as
/// without a readable one, only later days in the quote make an end still to
/// come.
fn day_of_end(ended: &Value, quote: &str, today: NaiveDate) -> Option<NaiveDate> {
    let given = ended.get("day");
    let stated = given.and_then(Value::as_str);
    if given.is_some_and(Value::is_null) || stated.is_some_and(|day| day.trim().is_empty()) {
        return None;
    }
    let named = stated.and_then(|day| day_named_in(quote, day));
    named.or_else(|| only_later_dates(quote, today))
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

/// The items of `earlier` to list for `text`, at most [`LISTED_ITEMS`]: first
/// those whose title has the most of its words in the text, then live ones,
/// then those confirmed last.
pub(super) fn to_list<'a>(earlier: &'a [TrackItem], text: &str) -> Vec<&'a TrackItem> {
    let mut listed: Vec<&TrackItem> = earlier.iter().collect();
    if listed.len() > LISTED_ITEMS {
        let shown = text.to_lowercase();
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

/// What was dropped, for the CORPA companion.
pub(super) fn unquoted_section(unquoted: &[Unquoted], cloak: bool) -> String {
    let mut out = "## Dropped Values\n\nWhat the model read from a page that no quote there \
                   backs, or only one about another item, and ends announced for a day after \
                   this edition's.\n\n"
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

/// Sentences about what [`Reader`] left out. An announced end is not one of the
/// statements that no quote backs.
pub(super) fn reading_notes(unquoted: &[Unquoted], skipped: &[String]) -> Vec<String> {
    let mut notes = Vec::new();
    match unquoted.iter().filter(|dropped| !dropped.announced).count() {
        0 => {}
        1 => notes
            .push("1 statement was dropped, because no quote on the page backs it.".to_string()),
        n => notes.push(format!(
            "{n} statements were dropped, because no quotes on the pages back them."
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
