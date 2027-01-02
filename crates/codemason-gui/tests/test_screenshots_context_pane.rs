//! Pictures of the Context pane, for a person to review. See `screenshots.rs`
//! for how pictures are made.
//!
//! They go to `target/temp/screenshots/task-30`. After a visible change of the
//! pane, make them again:
//!
//! ```text
//! cargo nextest run -p codemason-gui --features screenshots -E 'test(test_screenshots_context_pane::)'
//! ```
//!
//! The session, its tools and its conversation are made up.

mod support;

use codemason_app_core::app::{ContextItem, ContextItems, ContextPartitionSnapshot};
use codemason_gui::panels::context::context_ui;
use egui_kittest::kittest::Queryable;

use crate::screenshots::{Theme, picture};

/// The pane is narrow, so a picture gives it the width it has in the window and
/// the height of the whole window.
const PANE: egui::Vec2 = egui::Vec2::new(420.0, 860.0);

/// A tool the next request sends, in `group`.
fn sent(name: &str, tokens: u64, group: &str) -> ContextItem {
    ContextItem {
        name: name.to_string(),
        tokens,
        sent: Some(true),
        group: Some(group.to_string()),
    }
}

/// A made-up snapshot of a session part way through a coding task: the provider
/// counted more than the partitions, so an `Unattributed` row shows, and lazy
/// loading is on with most of the catalogue deferred.
fn snapshot() -> ContextPartitionSnapshot {
    ContextPartitionSnapshot {
        system_prompt_tokens: 12_000,
        tool_catalog_tokens: 9_600,
        tool_metadata_tokens: 1_400,
        tool_advertised_count: 12,
        tool_deferred_count: 138,
        tool_loaded_count: 2,
        tool_deferred_tokens: 61_200,
        history_tokens: 18_000,
        history_message_count: 14,
        memory_message_count: 14,
        skills_tokens: 1_800,
        memory_tokens: 900,
        agents_md_tokens: 2_400,
        context_window_tokens: Some(200_000),
        last_input_tokens: 46_800,
        items: ContextItems {
            built_in_tools: vec![
                sent("list_allowed_dirs", 120, "core"),
                sent("load_tools", 260, "core"),
                sent("todo_write", 180, "core"),
                sent("edit_file", 640, "file"),
                sent("list_dir", 300, "file"),
                sent("read_file", 520, "file"),
                sent("write_file", 610, "file"),
                sent("git_diff", 410, "git"),
                sent("git_log", 380, "git"),
                sent("git_status", 290, "git"),
                sent("bash", 900, "shell"),
                sent("codeindex_search", 470, "codeindex"),
            ],
            mcp_tools: vec![ContextItem::new("atlassian: create_issue".to_string(), 480)],
            skills: vec![
                ContextItem::new("ui-refine".to_string(), 940),
                ContextItem::new("guards".to_string(), 520),
                ContextItem::new("simplify".to_string(), 340),
            ],
            memories: vec![
                ContextItem::new("#12 - 0.90 - 1.8 KB".to_string(), 520),
                ContextItem::new("#31 - 0.80 - 900 B".to_string(), 380),
            ],
            instruction_files: vec![
                ContextItem::new("AGENTS.md".to_string(), 1_900),
                ContextItem::new("AGENTS-LANGUAGE.md".to_string(), 500),
            ],
            history: vec![
                ContextItem::new("4 user messages".to_string(), 2_100),
                ContextItem::new("10 assistant messages".to_string(), 15_900),
            ],
        },
    }
}

#[test]
fn test_screenshots_context_pane() {
    for theme in Theme::ALL {
        picture(
            30,
            "context-pane-open-tools",
            PANE,
            theme,
            |ui, palette| {
                let mut app = support::make_app();
                app.session.context_snapshot_cache = Some(snapshot());
                app.session.last_input_tokens = 46_800;
                // The window is the made-up one, not the registry's.
                app.session.selected_model = None;
                app.session.agent_info.model = None;
                app.session.selected_model_ctx_window = Some(200_000);
                app.session.stream_out_bytes = 24_600;
                app.session.stream_in_bytes = 812_000;
                context_ui(ui, &mut app, palette);
            },
            |harness| {
                harness
                    .get_by_label_contains("Built-in tools (12 sent of 12)")
                    .click();
                harness.run();
            },
        );
    }
}

/// The pane with no window advertised, where `Free space` has no figure at all.
#[test]
fn test_screenshots_context_pane_window_unknown() {
    for theme in Theme::ALL {
        picture(
            30,
            "context-pane-window-unknown",
            PANE,
            theme,
            |ui, palette| {
                let mut app = support::make_app();
                app.session.context_snapshot_cache = Some(ContextPartitionSnapshot {
                    context_window_tokens: None,
                    ..snapshot()
                });
                app.session.last_input_tokens = 0;
                app.session.selected_model = None;
                app.session.agent_info.model = None;
                app.session.selected_model_ctx_window = None;
                context_ui(ui, &mut app, palette);
            },
            |_| {},
        );
    }
}
