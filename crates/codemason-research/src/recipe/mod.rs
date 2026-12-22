//! Research recipes: one small pipeline per research type.
//!
//! - [`kind`] - the research types and the options a run of one takes.
//! - [`depth_plan`] - the table of limits each depth sets for each type.
//!
//! Depends on [`crate::run_config`] for `Depth` and `Tier`.

pub mod depth_plan;
pub mod kind;

pub use depth_plan::{
    Bounds, ComparePlan, MAX_ALTERNATIVES, ReportPlan, TrackPlan, compare_plan, cost_line,
    report_plan, stated_count, track_plan,
};
pub use kind::{RecipeOptions, ResearchKind, continue_refusal, recipe_options};
