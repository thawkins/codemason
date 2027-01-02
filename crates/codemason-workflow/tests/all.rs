//! Consolidated integration-test target: one test binary per crate.
//!
//! Each `tests/test_*.rs` file is included as a child module via `#[path]`.
//! This crate is pure (no env, cwd or filesystem writes), so it needs no
//! global lock or scratch directory.

#[path = "test_ask_answers.rs"]
mod test_ask_answers;
#[path = "test_ask_format.rs"]
mod test_ask_format;
#[path = "test_condition.rs"]
mod test_condition;
#[path = "test_condition_format.rs"]
mod test_condition_format;
#[path = "test_desktop_format.rs"]
mod test_desktop_format;
#[path = "test_dry_run.rs"]
mod test_dry_run;
#[path = "test_edit.rs"]
mod test_edit;
#[path = "test_foreach_format.rs"]
mod test_foreach_format;
#[path = "test_items.rs"]
mod test_items;
#[path = "test_layout.rs"]
mod test_layout;
#[path = "test_model.rs"]
mod test_model;
#[path = "test_proposal.rs"]
mod test_proposal;
#[path = "test_splice.rs"]
mod test_splice;
#[path = "test_state.rs"]
mod test_state;
#[path = "test_team_format.rs"]
mod test_team_format;
#[path = "test_template.rs"]
mod test_template;
#[path = "test_validate.rs"]
mod test_validate;
