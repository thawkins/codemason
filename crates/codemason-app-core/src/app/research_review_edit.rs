//! The changes a person makes to the list of a waiting comparison or tracker.
//!
//! The review screen calls these on [`PendingReview::plan`] and then tells the
//! App ([`App::research_review_edited`]). Names are cleaned and told apart by
//! the run's own rules, and the limits are the run's own, so what the screen
//! accepts is what the run works from.
//!
//! [`PendingReview::plan`]: super::research_review::PendingReview::plan
//! [`App::research_review_edited`]: super::App::research_review_edited
//!
//! Dependencies: `codemason-research` (the plan, its limits and name rules).

pub use codemason_research::recipe::evidence::NAME_CHARS;
pub use codemason_research::recipe::track::MAX_DETAILS;
pub use codemason_research::recipe::{
    Alternative, Better, MAX_ALTERNATIVES, Property, plan_problem,
};
pub use codemason_research::{RecipePlan, ResearchKind, ReviewDecision};

use codemason_research::document::without_escapes;
use codemason_research::recipe::compare::name_key;
use codemason_research::recipe::evidence::clean_name;

/// What became of a name that was added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Added {
    /// It is on the list now.
    Yes,
    /// The list has it already, perhaps spelled a little differently.
    AlreadyThere,
    /// Nothing is left of it once it is cleaned.
    Blank,
}

/// Put `name` on a comparison's list, marked as the user's own.
///
/// A name the run found and did not pick moves over from "also seen", with the
/// sites behind it, as the run itself takes it.
///
/// # Arguments
/// * `plan` - the comparison's plan.
/// * `name` - the name as typed.
///
/// # Errors
/// Why it was refused, as a sentence: the list is full.
pub fn add_alternative(plan: &mut RecipePlan, name: &str) -> Result<Added, String> {
    let name = clean_name(name);
    let key = name_key(&name);
    if key.is_empty() {
        return Ok(Added::Blank);
    }
    if plan.alternatives.iter().any(|a| name_key(&a.name) == key) {
        return Ok(Added::AlreadyThere);
    }
    if plan.alternatives.len() >= MAX_ALTERNATIVES {
        return Err(format!(
            "A comparison holds at most {MAX_ALTERNATIVES} alternatives. Remove one to add {}.",
            plain_name(&name)
        ));
    }
    let seen = plan.also_seen.iter().position(|a| name_key(&a.name) == key);
    plan.alternatives.push(match seen {
        Some(index) => plan.also_seen.remove(index),
        None => Alternative {
            name,
            sites: 0,
            yours: true,
            named_by: Vec::new(),
        },
    });
    Ok(Added::Yes)
}

/// Whether no site named `alternative`: it is there because the user typed it.
#[must_use]
pub fn is_typed(alternative: &Alternative) -> bool {
    alternative.yours && alternative.sites == 0
}

/// Take the alternative at `index` off the list. One that a site named goes to
/// the front of "also seen", from where it can be taken back; one that was only
/// typed is gone, because no page was seen to name it.
pub fn remove_alternative(plan: &mut RecipePlan, index: usize) {
    if index < plan.alternatives.len() {
        let removed = plan.alternatives.remove(index);
        if !is_typed(&removed) {
            plan.also_seen.insert(0, removed);
        }
    }
}

/// Put a property, or a tracker's detail, on the list with the run's own
/// defaults ([`Property::named`]).
///
/// # Arguments
/// * `plan` - the plan.
/// * `name` - the name as typed.
///
/// # Errors
/// Why it was refused, as a sentence: a tracker's list is full.
pub fn add_property(plan: &mut RecipePlan, name: &str) -> Result<Added, String> {
    let name = clean_name(name);
    let key = name_key(&name);
    if key.is_empty() {
        return Ok(Added::Blank);
    }
    if plan.properties.iter().any(|p| name_key(&p.name) == key) {
        return Ok(Added::AlreadyThere);
    }
    if plan.kind == ResearchKind::Track && plan.properties.len() >= MAX_DETAILS {
        return Err(format!(
            "A tracker records at most {MAX_DETAILS} details. Remove one to add {}.",
            plain_name(&name)
        ));
    }
    plan.properties.push(Property::named(&name));
    Ok(Added::Yes)
}

/// [`add_property`], but a property that was taken off the list comes back as it
/// was, with its direction, its weight and what it looks for.
///
/// # Arguments
/// * `plan` - the plan.
/// * `removed` - the properties taken off the list; one that is back leaves it.
/// * `name` - the name as typed or pressed.
///
/// # Errors
/// As [`add_property`].
pub fn add_property_again(
    plan: &mut RecipePlan,
    removed: &mut Vec<Property>,
    name: &str,
) -> Result<Added, String> {
    let added = add_property(plan, name)?;
    let key = name_key(&clean_name(name));
    if added == Added::Yes
        && let Some(index) = removed.iter().position(|p| name_key(&p.name) == key)
        && let Some(last) = plan.properties.last_mut()
    {
        *last = removed.remove(index);
    }
    Ok(added)
}

/// A name or value of the plan as a reader sees it: without the escapes it is
/// kept with for the report's tables, and made safe as [`plain_text`] does.
#[must_use]
pub fn plain_name(name: &str) -> String {
    plain_text(&without_escapes(name))
}

/// `text` on one line, without control characters and the invisible characters
/// that change the direction of a text or hide in it.
#[must_use]
pub fn plain_text(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    without_hidden(&line)
}

/// `text` without control characters, its line breaks included, and the
/// invisible characters that change the direction of a text or hide in it.
pub(crate) fn without_hidden(text: &str) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{61c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
    };
    text.replace(hidden, "")
}
