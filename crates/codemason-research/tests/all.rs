//! Consolidated integration-test target: one test binary per crate.
//!
//! Each former top-level `tests/test_*.rs` file is included as a child
//! module via `#[path]`, so it keeps its own file-relative `mod` /
//! `#[path]` resolution and its `test_<file>::<fn>` test name. See
//! `AGENTS.md` ("Test Layout") and
//! `docs/reports/testconsolidation-review.md`.

#![allow(clippy::duplicate_mod)]
// ^ Intentional: each `#[path]`-included child file declares its own
// `mod support;` / `mod <fixture>;`, so a shared helper file is a module of
// several children. Under one-binary-per-crate that loads it more than once,
// which clippy::duplicate_mod flags; hoisting it would require editing every
// child file. See AGENTS.md ("Test Layout").
#![allow(unsafe_code)]
// ^ Intentional: the Rust 2024 `std::env::set_var` / `remove_var` migration made
// both calls `unsafe`, and a file-level opt-in is the sanctioned test use
// (AGENTS.md, "Core Code Rules"). `test_deck_determinism.rs` sets the provider
// credential variables and restores them inside one case, to prove a
// provider-configured and a provider-free environment render the same deck
// (spec `diffdeck` FR-021).

// Scratch directories under target/temp/ (see target_temp.rs).
#[path = "target_temp.rs"]
mod target_temp;
#[allow(unused_imports)]
pub use target_temp::{test_temp_dir, test_temp_root};

// Crate-root shims: `src/session/fallback.rs` (included by
// `test_session_fallback.rs` below via `#[path]`) refers to `crate::document`
// and `crate::source`, which must exist at this binary's root. The prelude file
// is the single source of truth for those re-exports.
#[path = "all_prelude.rs"]
mod all_prelude;

pub use all_prelude::{document, source};

// Report/companion path helpers, so a child reachable as `crate::` can resolve
// a run's dated output without joining a hardcoded file name.
pub use all_prelude::{research_corpa_path, research_report_path};

#[path = "test_analysis_engine.rs"]
mod test_analysis_engine;
#[path = "test_analysis_engine_builders.rs"]
mod test_analysis_engine_builders;
#[path = "test_assemble_imrad.rs"]
mod test_assemble_imrad;
#[path = "test_chapter.rs"]
mod test_chapter;
#[path = "test_chunked_synthesis_diagram.rs"]
mod test_chunked_synthesis_diagram;
#[path = "test_clarification_brief_entity.rs"]
mod test_clarification_brief_entity;
#[path = "test_cli_parser_full.rs"]
mod test_cli_parser_full;
#[path = "test_cli_review_fixes.rs"]
mod test_cli_review_fixes;
#[path = "test_cli_session_event_json.rs"]
mod test_cli_session_event_json;
#[path = "test_comparison_table.rs"]
mod test_comparison_table;
#[path = "test_concepts_format.rs"]
mod test_concepts_format;
#[path = "test_concepts_section.rs"]
mod test_concepts_section;
#[path = "test_contradiction.rs"]
mod test_contradiction;
#[path = "test_control_char_sanitization.rs"]
mod test_control_char_sanitization;
#[path = "test_corpa_companion.rs"]
mod test_corpa_companion;
#[path = "test_corpus_critic.rs"]
mod test_corpus_critic;
#[path = "test_deck_bullet_safety.rs"]
mod test_deck_bullet_safety;
#[path = "test_deck_cli.rs"]
mod test_deck_cli;
#[path = "test_deck_condense.rs"]
mod test_deck_condense;
#[path = "test_deck_determinism.rs"]
mod test_deck_determinism;
#[path = "test_deck_diff.rs"]
mod test_deck_diff;
#[path = "test_deck_enrich.rs"]
mod test_deck_enrich;
#[path = "test_deck_event_json.rs"]
mod test_deck_event_json;
#[path = "test_deck_extract.rs"]
mod test_deck_extract;
#[path = "test_deck_identity.rs"]
mod test_deck_identity;
#[path = "test_deck_orchestrate.rs"]
mod test_deck_orchestrate;
#[path = "test_deck_parse.rs"]
mod test_deck_parse;
#[path = "test_deck_pptx.rs"]
mod test_deck_pptx;
#[path = "test_deck_progress.rs"]
mod test_deck_progress;
#[path = "test_deck_real_report.rs"]
mod test_deck_real_report;
#[path = "test_deck_refusals.rs"]
mod test_deck_refusals;
#[path = "test_deck_render.rs"]
mod test_deck_render;
#[path = "test_deck_select.rs"]
mod test_deck_select;
#[path = "test_dissertation_chapters.rs"]
mod test_dissertation_chapters;
#[path = "test_documented_commands.rs"]
mod test_documented_commands;
#[path = "test_domain_filter.rs"]
mod test_domain_filter;
#[path = "test_finding_numbers.rs"]
mod test_finding_numbers;
#[path = "test_findings_diagram_section.rs"]
mod test_findings_diagram_section;
#[path = "test_findings_diagram_section_skeleton.rs"]
mod test_findings_diagram_section_skeleton;
#[path = "test_gap_fill_limits.rs"]
mod test_gap_fill_limits;
#[path = "test_hit_author_propagation.rs"]
mod test_hit_author_propagation;
#[path = "test_hyperresearch_manual.rs"]
mod test_hyperresearch_manual;
#[path = "test_item_cache_freshness.rs"]
mod test_item_cache_freshness;
mod test_llm_completion;
#[path = "test_max_queries.rs"]
mod test_max_queries;
#[path = "test_ms04_source_neutralisation.rs"]
mod test_ms04_source_neutralisation;
#[path = "test_newsletter_format.rs"]
mod test_newsletter_format;
#[path = "test_no_percall_regex.rs"]
mod test_no_percall_regex;
#[path = "test_open_access_helpers.rs"]
mod test_open_access_helpers;
#[path = "test_output_limits_ordering.rs"]
mod test_output_limits_ordering;
#[path = "test_parse_model_ref.rs"]
mod test_parse_model_ref;
#[path = "test_patcher_extra.rs"]
mod test_patcher_extra;
#[path = "test_plan_review.rs"]
mod test_plan_review;
#[path = "test_property.rs"]
mod test_property;
#[path = "test_provider_stats.rs"]
mod test_provider_stats;
#[path = "test_recipe_cells.rs"]
mod test_recipe_cells;
#[path = "test_recipe_cli.rs"]
mod test_recipe_cli;
#[path = "test_recipe_compare_changes.rs"]
mod test_recipe_compare_changes;
#[path = "test_recipe_compare_render.rs"]
mod test_recipe_compare_render;
#[path = "test_recipe_compare_run.rs"]
mod test_recipe_compare_run;
#[path = "test_recipe_depth_plan.rs"]
mod test_recipe_depth_plan;
#[path = "test_recipe_discover.rs"]
mod test_recipe_discover;
#[path = "test_recipe_events.rs"]
mod test_recipe_events;
#[path = "test_recipe_export.rs"]
mod test_recipe_export;
#[path = "test_recipe_model.rs"]
mod test_recipe_model;
#[path = "test_recipe_newsletter.rs"]
mod test_recipe_newsletter;
#[path = "test_recipe_report_depth.rs"]
mod test_recipe_report_depth;
#[path = "test_recipe_score.rs"]
mod test_recipe_score;
#[path = "test_recipe_setup.rs"]
mod test_recipe_setup;
#[path = "test_recipe_snapshot.rs"]
mod test_recipe_snapshot;
#[path = "test_recipe_support.rs"]
mod test_recipe_support;
#[path = "test_recipe_track_diff.rs"]
mod test_recipe_track_diff;
#[path = "test_recipe_track_from_report.rs"]
mod test_recipe_track_from_report;
#[path = "test_recipe_track_run.rs"]
mod test_recipe_track_run;
#[path = "test_reconcile.rs"]
mod test_reconcile;
#[path = "test_research_ask.rs"]
mod test_research_ask;
#[path = "test_research_baseline.rs"]
mod test_research_baseline;
#[path = "test_research_citations_resolve.rs"]
mod test_research_citations_resolve;
#[path = "test_research_collection.rs"]
mod test_research_collection;
#[path = "test_research_config_event.rs"]
mod test_research_config_event;
#[path = "test_research_config_fallbacks.rs"]
mod test_research_config_fallbacks;
#[path = "test_research_export.rs"]
mod test_research_export;
#[path = "test_research_extract.rs"]
mod test_research_extract;
#[path = "test_research_late_failure.rs"]
mod test_research_late_failure;
#[path = "test_research_tier_steps.rs"]
mod test_research_tier_steps;
#[path = "test_run_counters.rs"]
mod test_run_counters;

#[path = "test_research_cancel.rs"]
mod test_research_cancel;
mod test_research_concepts_overlap;
mod test_research_corpus_offload;
#[path = "test_research_create_synthesis.rs"]
mod test_research_create_synthesis;
#[path = "test_research_e2e.rs"]
mod test_research_e2e;
mod test_research_index_incremental;
#[path = "test_research_integration.rs"]
mod test_research_integration;
#[path = "test_research_invocation_frontmatter.rs"]
mod test_research_invocation_frontmatter;
#[path = "test_research_invocation_replay.rs"]
mod test_research_invocation_replay;
#[path = "test_research_limits.rs"]
mod test_research_limits;
#[path = "test_research_output_limit_args.rs"]
mod test_research_output_limit_args;
#[path = "test_research_resume.rs"]
mod test_research_resume;
#[path = "test_research_run_claim.rs"]
mod test_research_run_claim;
#[path = "test_research_run_request.rs"]
mod test_research_run_request;
#[path = "test_scoreboard.rs"]
mod test_scoreboard;
#[path = "test_scoreboard_imrad.rs"]
mod test_scoreboard_imrad;
#[path = "test_scoreboard_reductions.rs"]
mod test_scoreboard_reductions;
#[path = "test_scoreboard_report.rs"]
mod test_scoreboard_report;
#[path = "test_search_budget.rs"]
mod test_search_budget;
#[path = "test_search_budget_gatherer.rs"]
mod test_search_budget_gatherer;
#[path = "test_search_retry_clamp.rs"]
mod test_search_retry_clamp;
#[path = "test_session_fallback.rs"]
mod test_session_fallback;
#[path = "test_session_topic.rs"]
mod test_session_topic;
#[path = "test_session_topic_extra.rs"]
mod test_session_topic_extra;
#[path = "test_site_rules.rs"]
mod test_site_rules;
#[path = "test_source_formats.rs"]
mod test_source_formats;
#[path = "test_source_support.rs"]
mod test_source_support;
#[path = "test_source_vault.rs"]
mod test_source_vault;
mod test_synthesis_budget;
#[path = "test_template_merge.rs"]
mod test_template_merge;
#[path = "test_title_extraction.rs"]
mod test_title_extraction;
#[path = "test_url_cloak.rs"]
mod test_url_cloak;
#[path = "test_verify_func065.rs"]
mod test_verify_func065;
#[path = "test_web_gather_log.rs"]
mod test_web_gather_log;
#[path = "test_web_gatherer_age_filter.rs"]
mod test_web_gatherer_age_filter;
#[path = "test_web_gatherer_engine_exclusion.rs"]
mod test_web_gatherer_engine_exclusion;
#[path = "test_web_gatherer_exclusions.rs"]
mod test_web_gatherer_exclusions;
#[path = "test_web_gatherer_helpers.rs"]
mod test_web_gatherer_helpers;
#[path = "test_web_search_tool_exclusions.rs"]
mod test_web_search_tool_exclusions;
#[path = "test_web_time_deadline.rs"]
mod test_web_time_deadline;

/// Redirects the user-profile variables before any test runs.
#[path = "../../../tests/common/profile_isolation.rs"]
mod profile_isolation;
