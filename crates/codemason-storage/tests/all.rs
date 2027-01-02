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

#[path = "test_activity_concurrent.rs"]
mod test_activity_concurrent;
#[path = "test_activity_event_id.rs"]
mod test_activity_event_id;
#[path = "test_activity_jsonl_export.rs"]
mod test_activity_jsonl_export;
#[path = "test_activity_log.rs"]
mod test_activity_log;
#[path = "test_activity_model_message.rs"]
mod test_activity_model_message;
#[path = "test_activity_model_step.rs"]
mod test_activity_model_step;
#[path = "test_activity_mutation_rejected.rs"]
mod test_activity_mutation_rejected;
#[path = "test_activity_permission_decision.rs"]
mod test_activity_permission_decision;
#[path = "test_activity_resume.rs"]
mod test_activity_resume;
#[path = "test_activity_retention.rs"]
mod test_activity_retention;
#[path = "test_activity_termination.rs"]
mod test_activity_termination;
#[path = "test_activity_tool_call.rs"]
mod test_activity_tool_call;
#[path = "test_autofix_binding_scoped_migration.rs"]
mod test_autofix_binding_scoped_migration;
#[path = "test_autofix_dedup.rs"]
mod test_autofix_dedup;
#[path = "test_autofix_pause_guard.rs"]
mod test_autofix_pause_guard;
#[path = "test_autofix_reason_migration.rs"]
mod test_autofix_reason_migration;
#[path = "test_automerge_column_migration.rs"]
mod test_automerge_column_migration;
#[path = "test_automerge_rebind.rs"]
mod test_automerge_rebind;
#[path = "test_background_tasks_crud.rs"]
mod test_background_tasks_crud;
#[path = "test_compaction_prune.rs"]
mod test_compaction_prune;
#[path = "test_compaction_role.rs"]
mod test_compaction_role;
#[path = "test_credential_key_file.rs"]
mod test_credential_key_file;
#[path = "test_dead_tables_dropped.rs"]
mod test_dead_tables_dropped;
#[path = "test_delete_messages_by_id.rs"]
mod test_delete_messages_by_id;
#[path = "test_deleted_sessions.rs"]
mod test_deleted_sessions;
#[path = "test_desk_switch.rs"]
mod test_desk_switch;
#[path = "test_discovered_models.rs"]
mod test_discovered_models;
#[path = "test_drift_checks.rs"]
mod test_drift_checks;
#[path = "test_foreign_keys_enforced.rs"]
mod test_foreign_keys_enforced;
#[path = "test_format_version_cache.rs"]
mod test_format_version_cache;
#[path = "test_initiative_lifecycle.rs"]
mod test_initiative_lifecycle;
#[path = "test_initiatives.rs"]
mod test_initiatives;
#[path = "test_installation_id.rs"]
mod test_installation_id;
#[path = "test_job_workflows.rs"]
mod test_job_workflows;
#[path = "test_knowledge_graph_crud.rs"]
mod test_knowledge_graph_crud;
#[path = "test_memory_crud.rs"]
mod test_memory_crud;
#[path = "test_memory_project_migration.rs"]
mod test_memory_project_migration;
#[path = "test_message_parts_update.rs"]
mod test_message_parts_update;
#[path = "test_message_retention.rs"]
mod test_message_retention;
#[path = "test_message_search.rs"]
mod test_message_search;
#[path = "test_message_size_cap.rs"]
mod test_message_size_cap;
#[path = "test_ms04_diff_boundary.rs"]
mod test_ms04_diff_boundary;
#[path = "test_pr_reviews.rs"]
mod test_pr_reviews;
#[path = "test_pr_reviews_migration.rs"]
mod test_pr_reviews_migration;
#[path = "test_project_properties.rs"]
mod test_project_properties;
#[path = "test_projects_crud.rs"]
mod test_projects_crud;
#[path = "test_projects_migration.rs"]
mod test_projects_migration;
#[path = "test_provider_auth_store.rs"]
mod test_provider_auth_store;
#[path = "test_reader_concurrency.rs"]
mod test_reader_concurrency;
#[path = "test_referenced_attachments.rs"]
mod test_referenced_attachments;
#[path = "test_replace_messages.rs"]
mod test_replace_messages;
#[path = "test_run_cost_parts.rs"]
mod test_run_cost_parts;
#[path = "test_run_cost_summaries.rs"]
mod test_run_cost_summaries;
#[path = "test_scheduled_app_jobs.rs"]
mod test_scheduled_app_jobs;
#[path = "test_scheduled_jobs.rs"]
mod test_scheduled_jobs;
#[path = "test_scheduled_migration.rs"]
mod test_scheduled_migration;
#[path = "test_schema_version_35.rs"]
mod test_schema_version_35;
#[path = "test_schema_version_fast_path.rs"]
mod test_schema_version_fast_path;
#[path = "test_session_delete_fork.rs"]
mod test_session_delete_fork;
#[path = "test_session_grouping.rs"]
mod test_session_grouping;
#[path = "test_session_loops.rs"]
mod test_session_loops;
#[path = "test_session_notices.rs"]
mod test_session_notices;
#[path = "test_session_request_history.rs"]
mod test_session_request_history;
#[path = "test_sessions_list_plan.rs"]
mod test_sessions_list_plan;
#[path = "test_settings_and_file_storage.rs"]
mod test_settings_and_file_storage;
#[path = "test_sidebar_sections.rs"]
mod test_sidebar_sections;
#[path = "test_snapshot_expand.rs"]
mod test_snapshot_expand;
#[path = "test_snapshot_restore.rs"]
mod test_snapshot_restore;
#[path = "test_storage_transactions.rs"]
mod test_storage_transactions;
#[path = "test_task_crud.rs"]
mod test_task_crud;
#[path = "test_task_cycle.rs"]
mod test_task_cycle;
#[path = "test_task_dag.rs"]
mod test_task_dag;
#[path = "test_task_delete_and_snapshot_bounds.rs"]
mod test_task_delete_and_snapshot_bounds;
#[path = "test_tasks_list_plan.rs"]
mod test_tasks_list_plan;
#[path = "test_todos_migration.rs"]
mod test_todos_migration;
#[path = "test_trigger_rules_migration.rs"]
mod test_trigger_rules_migration;
#[path = "test_trigger_rules_table.rs"]
mod test_trigger_rules_table;
#[path = "test_update_session_missing.rs"]
mod test_update_session_missing;
#[path = "test_usage_stats.rs"]
mod test_usage_stats;
#[path = "test_wal_warmup.rs"]
mod test_wal_warmup;
#[path = "test_warm_index_scan.rs"]
mod test_warm_index_scan;
#[path = "test_workflow_parts.rs"]
mod test_workflow_parts;
#[path = "test_workflow_runs.rs"]
mod test_workflow_runs;
#[path = "test_workflow_team_parts.rs"]
mod test_workflow_team_parts;
#[path = "test_workflow_waits.rs"]
mod test_workflow_waits;

/// Redirects the user-profile variables before any test runs.
#[path = "../../../tests/common/profile_isolation.rs"]
mod profile_isolation;
