//! Which new titles are other wordings of one item.
//!
//! A page can call an earlier item by a title that no rule of
//! [`match_items`](super::match_items) finds, and two pages can have two titles
//! for one new item. Such an item would be listed twice for good, so the model
//! is asked once about the titles that are new after all.
//!
//! Its answer is applied only where it cannot do much harm. Taking a new version
//! for an earlier one hides the news a tracker is for, so titles with different
//! version numbers are never one item, and neither are two titles of one page.
//! Every merge is listed in the CORPA companion.
//!
//! Depends on [`super::items`] for the rule about versions.

use std::collections::BTreeSet;

use serde_json::Value;

use super::extract::{LISTED_ITEMS, OTHER_THINGS, to_list};
use super::items::other_version;
use super::{Found, Matched, TrackItem};
use crate::recipe::evidence::{clean_name, fenced, same_value};
use crate::recipe::markdown::{page_text, put};
use crate::recipe::model::{REPLY_RULES, RecipeError, RecipeModel, index};
use crate::source::canonical_url;

/// A title and the item it is counted as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Merge {
    /// The title on the page.
    pub(super) title: String,
    /// The title of the item.
    pub(super) item: String,
}

/// What [`merge_titles`] did.
#[derive(Debug, Default)]
pub(super) struct Merged {
    /// The merges of new titles with each other. Those with an earlier item are
    /// among [`other_wordings`].
    pub(super) among_new: Vec<Merge>,
    /// There were more titles than the question lists.
    pub(super) cut: bool,
}

/// One line of the question: an earlier item, or a new title.
struct Line<'a> {
    earlier: Option<&'a TrackItem>,
    title: &'a str,
    /// The pages of this run that report it.
    pages: BTreeSet<String>,
    /// Its other wordings in this run.
    wordings: Vec<&'a str>,
}

impl<'a> Line<'a> {
    fn new(earlier: Option<&'a TrackItem>, title: &'a str, found: &[&'a Found]) -> Self {
        let urls = found.iter().map(|page| canonical_url(&page.evidence.url));
        Self {
            earlier,
            title,
            pages: urls.collect(),
            wordings: found.iter().map(|page| page.title.as_str()).collect(),
        }
    }

    /// Whether this and `other` can be one item.
    fn can_be(&self, other: &Self) -> bool {
        let differs = |line: &Self, title: &str| match line.earlier {
            Some(item) => item.is_other_version(title),
            None => other_version(line.title, title),
        };
        let versions = self.wordings.iter().any(|title| differs(other, title))
            || other.wordings.iter().any(|title| differs(self, title))
            || differs(self, other.title);
        !versions
            && self.pages.is_disjoint(&other.pages)
            && !(self.earlier.is_some() && other.earlier.is_some())
    }
}

/// The different titles of the new items, in the order they were found.
pub(super) fn new_titles(matched: &Matched) -> Vec<&str> {
    let mut titles: Vec<&str> = Vec::new();
    for found in &matched.new {
        if !titles.iter().any(|title| same_value(title, &found.title)) {
            titles.push(&found.title);
        }
    }
    titles
}

/// Ask which new titles are an earlier item or each other, and count them as
/// one in `matched`. The model is not asked when there is nothing to compare.
///
/// A group of titles is applied as a whole or not at all: when two of them
/// cannot be one item, nothing says which of the two the others are.
///
/// # Errors
/// The errors of [`RecipeModel::ask_json`]. `matched` is unchanged then.
pub(super) async fn merge_titles(
    model: &RecipeModel,
    earlier: &[TrackItem],
    matched: &mut Matched,
) -> Result<Merged, RecipeError> {
    let mut titles = new_titles(matched);
    let cut = titles.len() > LISTED_ITEMS || earlier.len() > LISTED_ITEMS;
    titles.truncate(LISTED_ITEMS);
    if titles.is_empty() || titles.len() + earlier.len() < 2 {
        return Ok(Merged::default());
    }
    let mut lines: Vec<Line<'_>> = Vec::new();
    for item in to_list(earlier, &titles.join(" ")) {
        let found = matched.known.iter().filter(|(id, _)| *id == item.id);
        let found: Vec<&Found> = found.flat_map(|(_, found)| found).collect();
        lines.push(Line::new(Some(item), &item.title, &found));
    }
    let first_new = lines.len();
    for title in titles {
        let found = matched.new.iter();
        let found: Vec<&Found> = found.filter(|f| same_value(&f.title, title)).collect();
        lines.push(Line::new(None, title, &found));
    }

    let listed = |lines: &[Line<'_>], from: usize| {
        let lines = lines.iter().enumerate();
        let lines = lines.map(|(at, line)| format!("{}: {}", from + at, clean_name(line.title)));
        lines.collect::<Vec<_>>().join("\n")
    };
    let system = format!("You keep the list of a tracker free of duplicates. {REPLY_RULES}");
    let prompt = format!(
        "Which of the new titles at the end name the same thing as an earlier item, or as each \
         other, only in other words? {OTHER_THINGS} When you are not sure, they are different: \
         leave the title out.\n\
         Reply with a JSON list of groups, each a list of the numbers that name one thing, or \
         [] when there is none.\n\nThe titles:\n{}",
        fenced(&format!(
            "Earlier items:\n{}\nNew titles:\n{}",
            listed(&lines[..first_new], 0),
            listed(&lines[first_new..], first_new)
        )),
    );
    let reply: Vec<Value> = model
        .ask_json("looking for duplicates", &system, &prompt)
        .await?;

    let mut into: Vec<(String, Option<String>, String)> = Vec::new();
    for group in groups(&reply, lines.len()) {
        let mut pairs = group
            .iter()
            .flat_map(|a| group.range(a + 1..).map(move |b| (a, b)));
        if !pairs.all(|(a, b)| lines[*a].can_be(&lines[*b])) {
            continue;
        }
        // Earlier items are listed first, so the first of a group is the one to
        // keep.
        let mut group = group.iter().map(|at| &lines[*at]);
        let Some(kept) = group.next() else {
            continue;
        };
        let id = kept.earlier.map(|item| item.id.clone());
        into.extend(group.map(|l| (l.title.to_string(), id.clone(), kept.title.to_string())));
    }
    apply(earlier, matched, &into);
    let among_new = into.into_iter().filter(|(_, id, _)| id.is_none());
    let among_new = among_new.map(|(title, _, item)| Merge { title, item });
    Ok(Merged {
        among_new: among_new.collect(),
        cut,
    })
}

/// The groups of the reply with numbers below `count`. Groups that share a
/// number are one.
fn groups(reply: &[Value], count: usize) -> Vec<BTreeSet<usize>> {
    let mut groups: Vec<BTreeSet<usize>> = Vec::new();
    for group in reply {
        let numbers = group.as_array().into_iter().flatten().filter_map(index);
        let mut group: BTreeSet<usize> = numbers.filter(|at| *at < count).collect();
        groups.retain(|other| {
            let apart = other.is_disjoint(&group);
            if !apart {
                group.extend(other);
            }
            apart
        });
        groups.push(group);
    }
    groups
}

/// Move the reports of each title of `into` to the item with the id, or give
/// them the title of the new item they are.
fn apply(earlier: &[TrackItem], matched: &mut Matched, into: &[(String, Option<String>, String)]) {
    let mut new = Vec::new();
    for mut found in std::mem::take(&mut matched.new) {
        let target = into.iter().find(|(t, _, _)| same_value(t, &found.title));
        match target {
            None => new.push(found),
            Some((_, None, title)) => {
                found.title.clone_from(title);
                new.push(found);
            }
            Some((_, Some(id), _)) => {
                match matched.known.iter_mut().find(|(known, _)| known == id) {
                    Some((_, pages)) => pages.push(found),
                    None => matched.known.push((id.clone(), vec![found])),
                }
            }
        }
    }
    matched.new = new;
    let place = |id: &str| earlier.iter().position(|item| item.id == id);
    matched.known.sort_by_key(|(id, _)| place(id));
}

/// The titles of `matched` that are an earlier item with another title, each
/// once: those the model named the item for, and those merged into it.
pub(super) fn other_wordings(earlier: &[TrackItem], matched: &Matched) -> Vec<Merge> {
    let mut merges: Vec<Merge> = Vec::new();
    for (id, found) in &matched.known {
        for item in earlier.iter().filter(|item| item.id == *id) {
            for page in found.iter().filter(|p| !same_value(&p.title, &item.title)) {
                let merge = Merge {
                    title: page.title.clone(),
                    item: item.title.clone(),
                };
                if !merges.contains(&merge) {
                    merges.push(merge);
                }
            }
        }
    }
    merges
}

/// The merges, for the CORPA companion.
pub(super) fn merges_section(merges: &[Merge], cloak: bool) -> String {
    let mut out = "## Merged Titles\n\nTitles on the pages that the run counts as an item with \
                   another title.\n\n"
        .to_string();
    if merges.is_empty() {
        out.push_str("_(none)_\n\n");
        return out;
    }
    out.push_str("| Title | Counted as |\n|---|---|\n");
    for merge in merges {
        let (title, item) = (
            page_text(&merge.title, cloak),
            page_text(&merge.item, cloak),
        );
        put(&mut out, format_args!("| {title} | {item} |\n"));
    }
    out.push('\n');
    out
}
