//! Research recipes: one small pipeline per research type.
//!
//! - [`kind`] - the research types and the options a run of one takes.
//! - [`depth_plan`] - the table of limits each depth sets for each type.
//! - [`events`] - the structured progress a run reports.
//! - [`report`] - the progress stages of the existing report pipeline.
//! - [`model`] - asking the model for JSON, and the recipe errors.
//! - [`evidence`] - page text for prompts, and quote-checked values from it.
//! - [`compare`] - the comparison: its options, cells, scores and report.
//! - [`track`] - the tracker: its items, snapshots and differences.
//! - [`run`] - what a run is given, and how it ends.
//! - [`stages`] - closes the stages of a run that ended early.
//! - `web` - the gather passes of a run, and what they add up to.
//! - `markdown` - text of pages and models as plain text in a report.
//! - [`setup`] - the saved `plan.json` and its review.
//!
//! Depends on [`crate::run_config`] for `Depth` and `Tier`, and on
//! [`crate::session`] for the event stream.

pub mod compare;
pub mod depth_plan;
pub mod events;
pub mod evidence;
pub mod kind;
pub(crate) mod markdown;
pub mod model;
pub mod report;
pub mod run;
pub mod setup;
pub mod stages;
pub mod track;
mod web;

pub use depth_plan::{
    Bounds, ComparePlan, MAX_ALTERNATIVES, ReportPlan, TrackPlan, compare_plan, cost_line,
    report_plan, stated_count, track_plan,
};
pub use events::{RecipeEvent, StageState};
pub use evidence::Evidence;
pub(crate) use kind::given_report_flags;
pub use kind::{
    OptionsRefusal, RecipeOptions, ResearchKind, continue_refusal, recipe_options,
    type_change_refusal,
};
pub use model::{RecipeError, RecipeModel};
pub use run::{RecipeWork, plan_problem};
pub use setup::{
    Alternative, Better, Property, RecipeGate, RecipePlan, ReviewDecision, load_plan, save_plan,
};
