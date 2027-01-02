//! Workflow file format, validation, templates and run rules for codemason.
//!
//! This crate is pure: no I/O, no async. It owns the types a workflow file
//! deserializes into ([`model`]), the checks that decide whether a file is
//! runnable ([`mod@validate`]), the form that a person fills in ([`form`]), the text inserted into prompts ([`template`]),
//! the rules for what runs next ([`state`]), the path a person tries out without starting anything
//! ([`mod@dry_run`]), where steps are drawn
//! ([`mod@layout`]), the edits a person can make to a file ([`edit`]) and how
//! part of its text is changed ([`mod@splice`]), and a list of edits that is
//! proposed, then made as a whole ([`mod@proposal`]). Dependencies: `serde`, `serde_json`,
//! `thiserror`.

#![deny(unsafe_code)]

pub mod condition;
pub mod dry_run;
pub mod edit;
pub mod form;
pub mod items;
pub mod layout;
pub mod model;
pub mod proposal;
pub mod splice;
pub mod state;
pub mod template;
pub mod validate;

pub use condition::{Compare, Decision, Value, ValueSource, With, condition_words, decide};
pub use dry_run::{Choice, DryEnd, DryRun, DryStep};
pub use edit::{Edit, EditError, Edited, apply, free_id, new_text};
pub use form::{
    AnswerError, Field, FieldType, MAX_ANSWER_BYTES, MAX_FIELDS, MAX_OPTIONS, answer_text,
    answers_json, asked_for,
};
pub use layout::{CARD, COLUMN, ROW, layout};
pub use model::{
    Exit, Input, Limits, Link, MAX_TEAM_AGENTS, MAX_VERSION, ParseError, Repeat, Role, Step,
    Workflow, is_valid_id, needed_version,
};
pub use proposal::{Change, Effect, Item, Mark, Misfit, Preview, Proposal, preview};
pub use splice::{Rename, SpliceError, splice};
pub use state::{Outcome, OutputView, RunState, StateError};
pub use template::{
    InputError, ItemText, Reference, TemplateError, answer_key, declined_output, is_invisible,
    neutralise_closing_tags, neutralise_opening_tags, references, rename_references, render,
    render_item, resolve_inputs, skipped_output, split_inputs, wrap_payload,
};
pub use validate::{Issue, MOST_ITEMS, Severity, validate};
