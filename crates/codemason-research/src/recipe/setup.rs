//! What a comparison or tracker works on: `plan.json`, and its review.
//!
//! A run settles its list of options and properties once, lets a
//! [`RecipeGate`] review it, and saves it with [`save_plan`]. Later runs of
//! the item load it with [`load_plan`] and keep the same list.
//!
//! Depends on [`crate::io`] for the item's folder and atomic writes.

use std::path::Path;

use async_trait::async_trait;
use serde::{Deserialize, Deserializer, Serialize};

use crate::io::{ResearchIo, ResearchIoError};
use crate::manager::ResearchError;
use crate::recipe::evidence::{clean_name, clean_value};
use crate::recipe::kind::ResearchKind;
use crate::recipe::model::RecipeError;
use crate::research_name::ResearchName;

/// The plan file's name inside the item's folder.
pub const PLAN_FILE: &str = "plan.json";

/// The version [`save_plan`] writes. Raise it when an older build would
/// misread the file.
const PLAN_VERSION: u64 = 1;

/// Which way a property is better.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Better {
    /// A higher number is better.
    Higher,
    /// A lower number is better.
    Lower,
    /// It is not a number: the model judges it.
    Judgement,
}

/// One thing the alternatives are compared on, or a tracker records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Property {
    /// Its name.
    pub name: String,
    /// What to look for on a page.
    pub look_for: String,
    /// Which way it is better.
    pub better: Better,
    /// How much it counts, 1 to 5. Any number read from JSON is brought into
    /// that range; code that sets the field keeps to it.
    #[serde(deserialize_with = "weight_in_range")]
    pub weight: u8,
}

impl Property {
    /// A property known only by its name, as one a person adds: it is looked
    /// for under that name and judged, at the middle weight.
    #[must_use]
    pub fn named(name: &str) -> Self {
        Self {
            name: name.to_string(),
            look_for: name.to_string(),
            better: Better::Judgement,
            weight: 3,
        }
    }
}

/// Read a weight, bringing a number outside 1 to 5 to the nearer end.
fn weight_in_range<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u8, D::Error> {
    // As f64, so that 0, -4, 900 and 3.0 are all read rather than refused.
    let weight = f64::deserialize(deserializer)?;
    Ok(weight.round().clamp(1.0, 5.0) as u8)
}

/// One option of a comparison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alternative {
    /// Its name.
    pub name: String,
    /// How many sites recommend it.
    pub sites: usize,
    /// The user named it.
    pub yours: bool,
    /// The sites behind it, as [`site_of`](crate::recipe::evidence::site_of)
    /// gives them, which the report lists.
    #[serde(default)]
    pub named_by: Vec<String>,
}

/// The settled list a run works from.
///
/// Names from pages or a model are cleaned with
/// [`clean_name`] before they go in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipePlan {
    /// The research type the plan is for.
    pub kind: ResearchKind,
    /// How the alternatives were ranked, as the review shows it.
    pub ranked_by: String,
    /// The options to compare. Empty for a tracker.
    pub alternatives: Vec<Alternative>,
    /// Options found but not picked, offered in the review.
    pub also_seen: Vec<Alternative>,
    /// What one option or tracked item is: "car", "release".
    pub item_kind: String,
    /// What to compare or record.
    pub properties: Vec<Property>,
}

impl RecipePlan {
    /// The plan in its valid form: weights within 1 to 5, texts that came from
    /// a page, a model or an edit cleaned, and entries whose name is then
    /// blank left out. Doing it twice changes nothing.
    ///
    /// Call it on the plan a [`RecipeGate`] returns, before working from it.
    /// [`save_plan`] writes this form, so a run that skipped it would work
    /// from another plan than the next run loads. `look_for` is left as it is:
    /// it goes into prompts, not into a table.
    #[must_use]
    pub fn normalised(mut self) -> Self {
        self.ranked_by = clean_value(&self.ranked_by);
        self.item_kind = clean_name(&self.item_kind);
        for list in [&mut self.alternatives, &mut self.also_seen] {
            for alternative in list.iter_mut() {
                alternative.name = clean_name(&alternative.name);
            }
            list.retain(|alternative| !alternative.name.is_empty());
        }
        for property in &mut self.properties {
            property.name = clean_name(&property.name);
            property.weight = property.weight.clamp(1, 5);
        }
        self.properties.retain(|property| !property.name.is_empty());
        self
    }
}

/// The answer to a plan review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewDecision {
    /// Run with this plan, which the reviewer may have edited: the caller
    /// puts it through [`RecipePlan::normalised`] first.
    Approve(RecipePlan),
    /// Stop the run.
    Cancel,
}

/// Something that reviews a run's plan: in the app, the person at the review
/// screen.
///
/// A session with no gate does not pause. The gate owns the waiting time: it
/// approves the plan unchanged when nobody answers in time, because only it
/// knows whether someone has started to edit. The caller must still stop
/// waiting when the run is cancelled.
#[async_trait]
pub trait RecipeGate: Send + Sync {
    /// Wait for the decision on `plan`.
    ///
    /// # Arguments
    /// * `name` - the research item's name.
    /// * `topic` - the run's topic.
    /// * `plan` - the plan the run proposes.
    async fn review(&self, name: &str, topic: &str, plan: RecipePlan) -> ReviewDecision;
}

/// The part of the file that says which build can read the rest.
#[derive(Deserialize)]
struct PlanHeader {
    #[serde(default)]
    version: u64,
}

/// The file as written.
#[derive(Serialize)]
struct PlanFile {
    version: u64,
    #[serde(flatten)]
    plan: RecipePlan,
}

/// The plan saved for item `name`, or `None` when it has none.
///
/// # Arguments
/// * `root` - the `research/` folder.
/// * `name` - the item.
///
/// # Errors
/// [`RecipeError::Plan`] when the file is there but is not a plan, or was
/// written by a newer version; [`RecipeError::Io`] when it cannot be read.
/// Neither may be treated as "no plan": the run would replace the user's list.
pub async fn load_plan(
    root: &Path,
    name: &ResearchName,
) -> Result<Option<RecipePlan>, RecipeError> {
    let path = ResearchIo::item_dir(root, name).join(PLAN_FILE);
    let text = match ResearchIo::read_file(&path).await {
        Ok(text) => text,
        Err(ResearchIoError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(ResearchError::from(e).into()),
    };
    let unusable = |reason: String| RecipeError::Plan {
        file: format!("{name}/{PLAN_FILE}"),
        reason,
    };
    // The version first: a newer file need not have this build's fields.
    let header: PlanHeader = serde_json::from_str(&text).map_err(|e| unusable(e.to_string()))?;
    if header.version > PLAN_VERSION {
        return Err(unusable(format!(
            "it was written by a newer codemason (plan version {}; this one reads up to {PLAN_VERSION})",
            header.version
        )));
    }
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|e| unusable(e.to_string()))
}

/// [`load_plan`] for a run of type `kind`.
///
/// # Errors
/// Those of [`load_plan`], and [`RecipeError::Plan`] when the plan is for
/// another type.
pub(crate) async fn load_plan_for(
    root: &Path,
    name: &ResearchName,
    kind: ResearchKind,
) -> Result<Option<RecipePlan>, RecipeError> {
    let plan = load_plan(root, name).await?;
    if let Some(other) = plan.as_ref().map(|plan| plan.kind).filter(|k| *k != kind) {
        return Err(RecipeError::Plan {
            file: format!("{name}/{PLAN_FILE}"),
            reason: format!("it is for a `{}` run", other.as_str()),
        });
    }
    Ok(plan)
}

/// Save `plan` for item `name`, in its [`RecipePlan::normalised`] form,
/// replacing any earlier one in one step.
///
/// # Arguments
/// * `root` - the `research/` folder.
/// * `name` - the item.
/// * `plan` - the settled plan.
///
/// # Errors
/// [`RecipeError::Io`] when the file cannot be written.
pub async fn save_plan(
    root: &Path,
    name: &ResearchName,
    plan: &RecipePlan,
) -> Result<(), RecipeError> {
    let file = PlanFile {
        version: PLAN_VERSION,
        plan: plan.clone().normalised(),
    };
    let text = serde_json::to_string_pretty(&file).map_err(|e| RecipeError::Plan {
        file: format!("{name}/{PLAN_FILE}"),
        reason: e.to_string(),
    })?;
    ResearchIo::atomic_write(ResearchIo::item_dir(root, name).join(PLAN_FILE), &text)
        .await
        .map_err(|e| ResearchError::from(e).into())
}
