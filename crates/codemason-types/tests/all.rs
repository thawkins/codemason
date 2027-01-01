//! Consolidated integration-test target: one test binary per crate.
//!
//! Each former top-level `tests/test_*.rs` file is included as a child
//! module via `#[path]`, so it keeps its own file-relative `mod` /
//! `#[path]` resolution and its `test_<file>::<fn>` test name. See
//! `AGENTS.md` ("Test Layout") and
//! `docs/reports/testconsolidation-review.md`.

// Scratch directories under target/temp/ (see target_temp.rs).
#[path = "target_temp.rs"]
mod target_temp;
#[allow(unused_imports)]
pub use target_temp::{test_temp_dir, test_temp_root};

/// The crate-wide lock serialising tests that touch a process-global (`set_current_dir`,
/// `set_var`, `HOME`, `XDG_CONFIG_HOME`).
///
/// Under nextest each test is its own process, but a `cargo test` run shares one,
/// so every mutating test in every child file must contend on the SAME mutex.
pub fn global_env_mutex() -> &'static std::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
}

/// Acquire [`global_env_mutex`], recovering from a poisoned lock.
pub fn global_env_lock() -> std::sync::MutexGuard<'static, ()> {
    global_env_mutex()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[path = "test_activity_event.rs"]
mod test_activity_event;
#[path = "test_app_job.rs"]
mod test_app_job;
#[path = "test_desk_action.rs"]
mod test_desk_action;
#[path = "test_desk_protocol.rs"]
mod test_desk_protocol;

#[path = "test_activity_projection_branches.rs"]
mod test_activity_projection_branches;

#[path = "test_autofix_text.rs"]
mod test_autofix_text;

#[path = "test_scheduled_run.rs"]
mod test_scheduled_run;

#[path = "test_caret.rs"]
mod test_caret;

#[path = "test_canonical_tool_parts.rs"]
mod test_canonical_tool_parts;

#[path = "test_cost.rs"]
mod test_cost;

#[path = "test_cli_out_macros.rs"]
mod test_cli_out_macros;

#[path = "test_schedule_clock_change.rs"]
mod test_schedule_clock_change;

#[path = "test_schedule_every_no_start.rs"]
mod test_schedule_every_no_start;

#[path = "test_schedule_from_past_every.rs"]
mod test_schedule_from_past_every;

#[path = "test_schedule_module.rs"]
mod test_schedule_module;

#[path = "test_schedule_description.rs"]
mod test_schedule_description;

#[path = "test_duration_parser.rs"]
mod test_duration_parser;

#[path = "test_event_bus_counters.rs"]
mod test_event_bus_counters;

#[path = "test_event_publish_move.rs"]
mod test_event_publish_move;

#[path = "test_event_variants.rs"]
mod test_event_variants;

#[path = "test_openai_account_events.rs"]
mod test_openai_account_events;

#[path = "test_finish_reason.rs"]
mod test_finish_reason;

#[path = "test_format_size.rs"]
mod test_format_size;

#[path = "test_fr032_dynamic_bridge.rs"]
mod test_fr032_dynamic_bridge;

#[path = "test_guard_file_helpers.rs"]
mod test_guard_file_helpers;

#[path = "test_html_plain_text.rs"]
mod test_html_plain_text;

#[path = "test_id_embedding_strutil_helpers.rs"]
mod test_id_embedding_strutil_helpers;

#[path = "test_image_part_serde.rs"]
mod test_image_part_serde;

#[path = "test_llm_serde.rs"]
mod test_llm_serde;

#[path = "test_message_display.rs"]
mod test_message_display;

#[path = "test_panic_guard.rs"]
mod test_panic_guard;

#[path = "test_read_capped.rs"]
mod test_read_capped;

#[path = "test_resource.rs"]
mod test_resource;

#[path = "test_question_default.rs"]
mod test_question_default;

#[path = "test_sanitize_helpers.rs"]
mod test_sanitize_helpers;

#[path = "test_sanitize_redact.rs"]
mod test_sanitize_redact;

#[path = "test_sanitize_terminal_module.rs"]
mod test_sanitize_terminal_module;

#[path = "test_schedule_parser.rs"]
mod test_schedule_parser;

#[path = "test_secret_registry_cap.rs"]
mod test_secret_registry_cap;

#[path = "test_shared_guards.rs"]
mod test_shared_guards;

#[path = "test_startup_timings.rs"]
mod test_startup_timings;

#[path = "test_structure_types.rs"]
mod test_structure_types;

#[path = "test_strutil.rs"]
mod test_strutil;

#[path = "test_strutil_boundaries.rs"]
mod test_strutil_boundaries;

#[path = "test_strutil_unittest.rs"]
mod test_strutil_unittest;

#[path = "test_thinking.rs"]
mod test_thinking;

#[path = "test_tool_args.rs"]
mod test_tool_args;

#[path = "test_trigger_module.rs"]
mod test_trigger_module;

#[path = "test_typed_args_decision.rs"]
mod test_typed_args_decision;

#[path = "test_trigger_types.rs"]
mod test_trigger_types;

#[path = "test_write_atomic.rs"]
mod test_write_atomic;

#[path = "test_credential_prefixes.rs"]
mod test_credential_prefixes;
#[path = "test_stored_output.rs"]
mod test_stored_output;
#[path = "test_unified_redaction.rs"]
mod test_unified_redaction;

/// Redirects the user-profile variables before any test runs.
#[path = "../../../tests/common/profile_isolation.rs"]
mod profile_isolation;
