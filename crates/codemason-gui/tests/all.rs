//! Consolidated integration-test target for `codemason-gui`.
//!
//! Every `tests/test_*.rs` file is a child module of this one binary (see
//! AGENTS-LANGUAGE.md, "Test Organization"). The binary-wide environment lock
//! lives here so every test that touches a process-global takes the same one.

// Each child file declares `#[path = "support/mod.rs"] mod support;`, so the
// helper is loaded once per child (AGENTS-LANGUAGE.md, "Test Organization").
#![allow(clippy::duplicate_mod)]

// Scratch directories under target/temp/ (see target_temp.rs).
#[path = "target_temp.rs"]
mod target_temp;
#[allow(unused_imports)]
pub use target_temp::{test_temp_dir, test_temp_root};

use std::sync::{Mutex, MutexGuard, OnceLock};

#[path = "../../codemason-app-core/tests/term_events/mod.rs"]
pub mod term_events;

#[path = "frame/mod.rs"]
pub mod frame;

// Pictures for review, which need a renderer (see screenshots.rs).
#[cfg(feature = "screenshots")]
#[path = "screenshots.rs"]
pub mod screenshots;
#[cfg(feature = "screenshots")]
#[path = "test_screenshots_context_pane.rs"]
mod test_screenshots_context_pane;
#[cfg(feature = "screenshots")]
#[path = "test_screenshots_delete_project.rs"]
mod test_screenshots_delete_project;
#[cfg(feature = "screenshots")]
#[path = "test_screenshots_job_notice.rs"]
mod test_screenshots_job_notice;
#[cfg(feature = "screenshots")]
#[path = "test_screenshots_loops.rs"]
mod test_screenshots_loops;
#[cfg(feature = "screenshots")]
#[path = "test_screenshots_readme.rs"]
mod test_screenshots_readme;
#[cfg(feature = "screenshots")]
#[path = "test_screenshots_research_card.rs"]
mod test_screenshots_research_card;
#[cfg(feature = "screenshots")]
#[path = "test_screenshots_research_create.rs"]
mod test_screenshots_research_create;
#[cfg(feature = "screenshots")]
#[path = "test_screenshots_research_list.rs"]
mod test_screenshots_research_list;
#[cfg(feature = "screenshots")]
#[path = "test_screenshots_research_review.rs"]
mod test_screenshots_research_review;
#[cfg(feature = "screenshots")]
#[path = "test_screenshots_research_view.rs"]
mod test_screenshots_research_view;
#[cfg(feature = "screenshots")]
#[path = "test_screenshots_scheduled.rs"]
mod test_screenshots_scheduled;
#[cfg(feature = "screenshots")]
#[path = "test_screenshots_session_map.rs"]
mod test_screenshots_session_map;
#[cfg(feature = "screenshots")]
#[path = "test_screenshots_workflows.rs"]
mod test_screenshots_workflows;

/// Disable, in `storage`, every provider the app would auto-detect from the
/// host environment (a credential env var, the Bedrock `AWS_*` pair, or
/// `OLLAMA_HOST`).
///
/// A CI runner or cloud container commonly exports `GITHUB_TOKEN` or AWS keys,
/// which `App::detect_provider` reports as configured Copilot / Bedrock. A test
/// asserting the "no provider" or "DB-stored provider" path calls this so it
/// does not depend on the host. Uses the same `provider_<id>_disabled` setting
/// the `/provider reset` flow writes, so no environment variable is mutated and
/// no lock is needed. Providers stored in the DB by the test itself stay
/// detectable unless their env var is also set on the host.
pub fn disable_host_providers(storage: &codemason_storage::Storage) {
    for (pid, _) in codemason_app_core::app::PROVIDER_LIST {
        let from_env = match *pid {
            "bedrock" => {
                std::env::var_os("AWS_ACCESS_KEY_ID").is_some()
                    || std::env::var_os("AWS_SECRET_ACCESS_KEY").is_some()
            }
            "ollama" => std::env::var_os("OLLAMA_HOST").is_some(),
            other => codemason_config::credential_env::provider_credential_env(other).is_some(),
        };
        if from_env {
            storage
                .set_setting(&format!("provider_{pid}_disabled"), "true")
                .expect("disable host-detected provider");
        }
    }
}

/// [`disable_host_providers`] on `app.storage`, then re-run provider detection
/// so `app.configured_provider` (computed when the app was built) reflects it.
pub fn without_host_providers(app: &mut codemason_app_core::app::App) {
    disable_host_providers(&app.storage);
    app.configured_provider = codemason_app_core::app::App::detect_provider(&app.storage);
}

/// Whether POSIX permission bits actually deny this process.
///
/// Root (or any process with `CAP_DAC_OVERRIDE`) reads and writes through
/// `0o000`/`0o500`, so a test that provokes a permission-denied error cannot
/// observe one there. Such a test calls this first and skips, rather than
/// failing for a reason unrelated to the code under test. Probed once per
/// process by writing into a `0o500` directory under `target/temp`.
///
/// Off Unix there is no mode-bit model to bypass, so this reports `true`.
#[cfg(not(unix))]
pub fn permission_bits_enforced() -> bool {
    true
}

/// See the non-Unix variant above for the contract.
#[cfg(unix)]
pub fn permission_bits_enforced() -> bool {
    use std::os::unix::fs::PermissionsExt;

    static ENFORCED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENFORCED.get_or_init(|| {
        let Ok(dir) = tempfile::tempdir_in(codemason_app_core::app::workspace_scratch_dir()) else {
            return true;
        };
        let Ok(()) = std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o500))
        else {
            return true;
        };
        let denied = std::fs::write(dir.path().join("probe"), b"").is_err();
        let _ = std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700));
        denied
    })
}

#[path = "test_activity_rows.rs"]
mod test_activity_rows;
#[path = "test_any_key_dialog_gui.rs"]
mod test_any_key_dialog_gui;
#[path = "test_app_id.rs"]
mod test_app_id;
#[path = "test_autofix_panel_gui.rs"]
mod test_autofix_panel_gui;
#[path = "test_autofix_row.rs"]
mod test_autofix_row;
#[path = "test_bridge.rs"]
mod test_bridge;
#[path = "test_cleanup_dialog_gui.rs"]
mod test_cleanup_dialog_gui;
#[path = "test_clipboard.rs"]
mod test_clipboard;
#[path = "test_code_index_dialog_gui.rs"]
mod test_code_index_dialog_gui;
#[path = "test_command_palette.rs"]
mod test_command_palette;
#[path = "test_dialog_bounds_gui.rs"]
mod test_dialog_bounds_gui;
#[path = "test_dialogs.rs"]
mod test_dialogs;
#[path = "test_dialogs_more.rs"]
mod test_dialogs_more;
#[path = "test_diff_pane.rs"]
mod test_diff_pane;
#[path = "test_dirs_dialog_gui.rs"]
mod test_dirs_dialog_gui;
#[path = "test_display_loss.rs"]
mod test_display_loss;
#[path = "test_dock.rs"]
mod test_dock;
#[path = "test_dock_tab_counts.rs"]
mod test_dock_tab_counts;
#[path = "test_document_panes.rs"]
mod test_document_panes;
#[path = "test_external_edit.rs"]
mod test_external_edit;
#[path = "test_files.rs"]
mod test_files;
#[path = "test_fonts.rs"]
mod test_fonts;
#[path = "test_gpu_report_throttle.rs"]
mod test_gpu_report_throttle;
#[path = "test_housekeeping.rs"]
mod test_housekeeping;
#[path = "test_image_load.rs"]
mod test_image_load;
#[path = "test_job_notice_gui.rs"]
mod test_job_notice_gui;
#[path = "test_keys.rs"]
mod test_keys;
#[path = "test_launch.rs"]
mod test_launch;
#[path = "test_main_thread.rs"]
mod test_main_thread;
#[path = "test_markdown.rs"]
mod test_markdown;
#[path = "test_markdown_table_border.rs"]
mod test_markdown_table_border;
#[path = "test_material_avatar_item.rs"]
mod test_material_avatar_item;
#[path = "test_material_badge.rs"]
mod test_material_badge;
#[path = "test_material_button.rs"]
mod test_material_button;
#[path = "test_material_card.rs"]
mod test_material_card;
#[path = "test_material_checkbox.rs"]
mod test_material_checkbox;
#[path = "test_material_chip.rs"]
mod test_material_chip;
#[path = "test_material_choice_card.rs"]
mod test_material_choice_card;
#[path = "test_material_dialog.rs"]
mod test_material_dialog;
#[path = "test_material_dialogs.rs"]
mod test_material_dialogs;
#[path = "test_material_drawer_count.rs"]
mod test_material_drawer_count;
#[path = "test_material_editable.rs"]
mod test_material_editable;
#[path = "test_material_feedback.rs"]
mod test_material_feedback;
#[path = "test_material_grid.rs"]
mod test_material_grid;
#[path = "test_material_icon_button.rs"]
mod test_material_icon_button;
#[path = "test_material_list.rs"]
mod test_material_list;
#[path = "test_material_literal.rs"]
mod test_material_literal;
#[path = "test_material_map_card.rs"]
mod test_material_map_card;
#[path = "test_material_menu.rs"]
mod test_material_menu;
#[path = "test_material_radio.rs"]
mod test_material_radio;
#[path = "test_material_rating.rs"]
mod test_material_rating;
#[path = "test_material_segmented.rs"]
mod test_material_segmented;
#[path = "test_material_select.rs"]
mod test_material_select;
#[path = "test_material_sheet.rs"]
mod test_material_sheet;
#[path = "test_material_step_card.rs"]
mod test_material_step_card;
#[path = "test_material_stepper.rs"]
mod test_material_stepper;
#[path = "test_material_strip.rs"]
mod test_material_strip;
#[path = "test_material_table.rs"]
mod test_material_table;
#[path = "test_material_tabs.rs"]
mod test_material_tabs;
#[path = "test_material_text_field.rs"]
mod test_material_text_field;
#[path = "test_material_thumbnail.rs"]
mod test_material_thumbnail;
#[path = "test_mcp_servers_dialog_gui.rs"]
mod test_mcp_servers_dialog_gui;
#[path = "test_menu.rs"]
mod test_menu;
#[path = "test_mermaid_gui.rs"]
mod test_mermaid_gui;
#[path = "test_messages.rs"]
mod test_messages;
#[path = "test_messages_windows.rs"]
mod test_messages_windows;
#[path = "test_openai_account_dialog_gui.rs"]
mod test_openai_account_dialog_gui;
#[path = "test_overlays.rs"]
mod test_overlays;
#[path = "test_palette.rs"]
mod test_palette;
#[path = "test_panel_cards.rs"]
mod test_panel_cards;
#[path = "test_panel_windows_alone.rs"]
mod test_panel_windows_alone;
#[path = "test_panel_windows_gui.rs"]
mod test_panel_windows_gui;
#[path = "test_panel_windows_keys.rs"]
mod test_panel_windows_keys;
#[path = "test_panels.rs"]
mod test_panels;
#[path = "test_permission_card.rs"]
mod test_permission_card;
#[path = "test_plan_widget.rs"]
mod test_plan_widget;
#[path = "test_prompt.rs"]
mod test_prompt;
#[path = "test_provider_credentials_gui.rs"]
mod test_provider_credentials_gui;
#[path = "test_provider_dialog_masking_gui.rs"]
mod test_provider_dialog_masking_gui;
#[path = "test_scheduled_dialog_gui.rs"]
mod test_scheduled_dialog_gui;
#[path = "test_scheduled_workflow_gui.rs"]
mod test_scheduled_workflow_gui;

#[path = "test_provider_dialog_reveal_gui.rs"]
mod test_provider_dialog_reveal_gui;
#[path = "test_question_answer_delay.rs"]
mod test_question_answer_delay;
#[path = "test_question_answer_route.rs"]
mod test_question_answer_route;
#[path = "test_question_confinement.rs"]
mod test_question_confinement;
#[path = "test_question_double_click.rs"]
mod test_question_double_click;
#[path = "test_question_expiry_render.rs"]
mod test_question_expiry_render;
#[path = "test_question_keyboard.rs"]
mod test_question_keyboard;
#[path = "test_question_no_panic.rs"]
mod test_question_no_panic;
#[path = "test_question_recommended_default.rs"]
mod test_question_recommended_default;
#[path = "test_question_render_cost.rs"]
mod test_question_render_cost;
#[path = "test_question_scroll.rs"]
mod test_question_scroll;
#[path = "test_question_secret_answer.rs"]
mod test_question_secret_answer;
#[path = "test_question_settled.rs"]
mod test_question_settled;
#[path = "test_question_transcript.rs"]
mod test_question_transcript;
#[path = "test_question_widget.rs"]
mod test_question_widget;
#[path = "test_quit_confirm_gui.rs"]
mod test_quit_confirm_gui;
#[path = "test_research.rs"]
mod test_research;
#[path = "test_research_create_dialog.rs"]
mod test_research_create_dialog;
#[path = "test_research_menu_gui.rs"]
mod test_research_menu_gui;
#[path = "test_research_review_dialog.rs"]
mod test_research_review_dialog;
#[path = "test_research_view_recipes.rs"]
mod test_research_view_recipes;
#[path = "test_research_view_sections.rs"]
mod test_research_view_sections;
#[path = "test_research_widget.rs"]
mod test_research_widget;
#[path = "test_ribbon_overflow_gui.rs"]
mod test_ribbon_overflow_gui;
#[path = "test_runtime_context.rs"]
mod test_runtime_context;
#[path = "test_sandboxes_dialog.rs"]
mod test_sandboxes_dialog;
#[path = "test_session_map_approvals.rs"]
mod test_session_map_approvals;
#[path = "test_session_map_gui.rs"]
mod test_session_map_gui;
#[path = "test_session_map_ids.rs"]
mod test_session_map_ids;
#[path = "test_session_map_jump.rs"]
mod test_session_map_jump;
#[path = "test_session_map_layout.rs"]
mod test_session_map_layout;
#[path = "test_session_map_motion.rs"]
mod test_session_map_motion;
#[path = "test_session_map_resume.rs"]
mod test_session_map_resume;
#[path = "test_session_map_window.rs"]
mod test_session_map_window;
#[path = "test_session_windows_dialogs.rs"]
mod test_session_windows_dialogs;
#[path = "test_session_windows_files.rs"]
mod test_session_windows_files;
#[path = "test_session_windows_gui.rs"]
mod test_session_windows_gui;
#[path = "test_session_windows_keys.rs"]
mod test_session_windows_keys;
#[path = "test_sessions_row_actions_gui.rs"]
mod test_sessions_row_actions_gui;
#[path = "test_sessions_row_card.rs"]
mod test_sessions_row_card;
#[path = "test_sessions_row_tooltip.rs"]
mod test_sessions_row_tooltip;
#[path = "test_sessions_team_rows_gui.rs"]
mod test_sessions_team_rows_gui;
#[path = "test_side_panel_padding.rs"]
mod test_side_panel_padding;
#[path = "test_side_panels.rs"]
mod test_side_panels;
#[path = "test_startup.rs"]
mod test_startup;
#[path = "test_status_bar.rs"]
mod test_status_bar;
#[path = "test_store_dialog_gui.rs"]
mod test_store_dialog_gui;
#[path = "test_theme.rs"]
mod test_theme;
#[path = "test_theme_editor_dialog.rs"]
mod test_theme_editor_dialog;
#[path = "test_window.rs"]
mod test_window;
#[path = "test_window_input.rs"]
mod test_window_input;

/// The one mutex that serialises every test mutating a process-global
/// (environment variables, cwd) in this binary.
pub fn global_env_mutex() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// Acquire [`global_env_mutex`], recovering the guard if a previous holder
/// panicked (a poisoned lock still serialises correctly).
pub fn global_env_lock() -> MutexGuard<'static, ()> {
    global_env_mutex()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A fresh, git-ignored scratch directory under `target/temp` with `prefix` in
/// its name.
///
/// Every test that needs a directory of its own uses this rather than a
/// hard-coded path, so two tests never share one and a run leaves the
/// repository byte-identical.
pub fn scratch_tempdir(prefix: &str) -> tempfile::TempDir {
    let root = codemason_app_core::app::workspace_scratch_dir();
    std::fs::create_dir_all(&root).expect("scratch root");
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(&root)
        .expect("scratch dir")
}

#[path = "test_about_gui.rs"]
mod test_about_gui;
#[path = "test_confirm_double_click_gui.rs"]
mod test_confirm_double_click_gui;
#[path = "test_connector_catalogue_mouse_gui.rs"]
mod test_connector_catalogue_mouse_gui;
#[path = "test_connector_catalogue_panel_gui.rs"]
mod test_connector_catalogue_panel_gui;
#[path = "test_connector_dialog_gui.rs"]
mod test_connector_dialog_gui;
#[path = "test_context_panel_layout_gui.rs"]
mod test_context_panel_layout_gui;
#[path = "test_context_panel_t002_gui.rs"]
mod test_context_panel_t002_gui;
#[path = "test_context_panel_t010_gui.rs"]
mod test_context_panel_t010_gui;
#[path = "test_context_panel_t012_gui.rs"]
mod test_context_panel_t012_gui;
#[path = "test_context_panel_t016_gui.rs"]
mod test_context_panel_t016_gui;
#[path = "test_gcf_indicator_gui.rs"]
mod test_gcf_indicator_gui;
#[path = "test_i18n_command_gui.rs"]
mod test_i18n_command_gui;
#[path = "test_input_queue_geometry_gui.rs"]
mod test_input_queue_geometry_gui;
#[path = "test_input_queue_menu_render_gui.rs"]
mod test_input_queue_menu_render_gui;
#[path = "test_layout_extra_gui.rs"]
mod test_layout_extra_gui;
#[path = "test_memory_clear_confirm_gui.rs"]
mod test_memory_clear_confirm_gui;
#[path = "test_memory_edit_gui.rs"]
mod test_memory_edit_gui;
#[path = "test_memory_panel_gui.rs"]
mod test_memory_panel_gui;
#[path = "test_output_view_footer_gui.rs"]
mod test_output_view_footer_gui;
#[path = "test_plugin_store_category_acceptance_gui.rs"]
mod test_plugin_store_category_acceptance_gui;
#[path = "test_plugin_store_failure_gui.rs"]
mod test_plugin_store_failure_gui;
#[path = "test_plugins_list_panel_gui.rs"]
mod test_plugins_list_panel_gui;
#[path = "test_project_delete_gui.rs"]
mod test_project_delete_gui;
#[path = "test_project_menu_gui.rs"]
mod test_project_menu_gui;
#[path = "test_render_cost_scaling_gui.rs"]
mod test_render_cost_scaling_gui;
#[path = "test_review_it_confirmation_gui.rs"]
mod test_review_it_confirmation_gui;
#[path = "test_reviews_dialog_gui.rs"]
mod test_reviews_dialog_gui;
#[path = "test_ribbon.rs"]
mod test_ribbon;
#[path = "test_router_dialog_material_gui.rs"]
mod test_router_dialog_material_gui;
#[path = "test_router_setup_gui.rs"]
mod test_router_setup_gui;
#[path = "test_session_menu_gui.rs"]
mod test_session_menu_gui;
#[path = "test_session_models_state_deep_gui.rs"]
mod test_session_models_state_deep_gui;
#[path = "test_sessions_sidebar_gui.rs"]
mod test_sessions_sidebar_gui;
#[path = "test_setup_selector_scroll_gui.rs"]
mod test_setup_selector_scroll_gui;
#[path = "test_slash_commands_gui.rs"]
mod test_slash_commands_gui;
#[path = "test_spec_menu_gui.rs"]
mod test_spec_menu_gui;
#[path = "test_spec_widget.rs"]
mod test_spec_widget;
#[path = "test_swarm_gui.rs"]
mod test_swarm_gui;
#[path = "test_tab_tear_off.rs"]
mod test_tab_tear_off;
#[path = "test_tasks_panel_gui.rs"]
mod test_tasks_panel_gui;
#[path = "test_teams_tui_gui.rs"]
mod test_teams_tui_gui;
#[path = "test_template_dialog_gui.rs"]
mod test_template_dialog_gui;
#[path = "test_text_cursor.rs"]
mod test_text_cursor;
#[path = "test_text_field_clipboard.rs"]
mod test_text_field_clipboard;
#[path = "test_title_bar.rs"]
mod test_title_bar;

#[path = "test_tool_list_gui.rs"]
mod test_tool_list_gui;
#[path = "test_websearch_dialog_gui.rs"]
mod test_websearch_dialog_gui;
#[path = "test_websearch_test_dialog_gui.rs"]
mod test_websearch_test_dialog_gui;
#[path = "test_workflow_ask_editor_gui.rs"]
mod test_workflow_ask_editor_gui;
#[path = "test_workflow_ask_gui.rs"]
mod test_workflow_ask_gui;
#[path = "test_workflow_canvas.rs"]
mod test_workflow_canvas;
#[path = "test_workflow_condition_gui.rs"]
mod test_workflow_condition_gui;
#[path = "test_workflow_drafting_story_gui.rs"]
mod test_workflow_drafting_story_gui;
#[path = "test_workflow_dry_run_gui.rs"]
mod test_workflow_dry_run_gui;
#[path = "test_workflow_editor_dialogs_gui.rs"]
mod test_workflow_editor_dialogs_gui;
#[path = "test_workflow_editor_gui.rs"]
mod test_workflow_editor_gui;
#[path = "test_workflow_foreach_gui.rs"]
mod test_workflow_foreach_gui;
#[path = "test_workflow_items_gui.rs"]
mod test_workflow_items_gui;
#[path = "test_workflow_panel_gui.rs"]
mod test_workflow_panel_gui;
#[path = "test_workflow_proposal_gui.rs"]
mod test_workflow_proposal_gui;
#[path = "test_workflow_settings_gui.rs"]
mod test_workflow_settings_gui;
#[path = "test_workflow_story_gui.rs"]
mod test_workflow_story_gui;
#[path = "test_workflow_tabs_gui.rs"]
mod test_workflow_tabs_gui;
#[path = "test_workflow_team_gui.rs"]
mod test_workflow_team_gui;
#[path = "test_workflow_widget_gui.rs"]
mod test_workflow_widget_gui;
#[path = "test_workflow_windows_gui.rs"]
mod test_workflow_windows_gui;
#[path = "test_workflow_windows_questions.rs"]
mod test_workflow_windows_questions;
#[path = "test_wrap_it_confirmation_gui.rs"]
mod test_wrap_it_confirmation_gui;

#[path = "test_desk_dialog.rs"]
mod test_desk_dialog;

/// Redirects the user-profile variables before any test runs.
#[path = "../../../tests/common/profile_isolation.rs"]
mod profile_isolation;
