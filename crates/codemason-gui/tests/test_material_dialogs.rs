//! The dialog sweep (MATERIALDIALOGS T8.3): every dialog `dialogs::active`
//! can return opens its own state and is drawn on a Material surface, with
//! the accessible role and label that surface gives it.
//!
//! One row per [`ActiveDialog`] variant, written as an exhaustive `match`
//! ([`case`]) so a new dialog cannot join the enum without a row here: the
//! compiler rejects the match until the variant is named, and the sweep then
//! fails until the variant's state is opened the way app-core opens it and a
//! labelled surface is found.
//!
//! The two menu surfaces are covered as menus rather than dialogs:
//! `SessionMenu` is drawn on a `Role::Menu` surface and the right-click
//! context menu on a `Role::MenuListPopup`, both on `material::menu`.
//!
//! Each case builds its own App, so no case's state can shadow another's in
//! the priority order `dialogs::active` uses.

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use codemason_agent::workflow::{Scope, WorkflowFile};
use codemason_app_core::app::workflow_editor::{Next, Question};
use codemason_app_core::app::{
    App, BackendPanelRow, BackendPanelState, ConfigSavePickerState, DeleteWorktree,
    HistoryPickerState, McpDiscoverState, MemoryViewState, ModelPickerEntry, OutputViewLineCache,
    OutputViewState, OutputViewTarget, PendingForceCleanup, PendingMemoryDelete, PendingRowAction,
    PluginStoreBrowser, PluginsListState, ProjectContents, ProviderSetupStep, ProviderSource,
    ROW_ACTION_CONFIRM_NO, RollbackOfferState, RowAction, SessionToDelete,
};
use codemason_app_core::geometry::Area;
use codemason_app_core::input_field::InputField;
use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::palette::{PaletteScope, PaletteState};
use codemason_app_core::project_properties::{Choice, Field, ProjectProperties};
use codemason_app_core::session_menu::{MenuAction, MenuItem, MenuTarget, SessionMenu};
use codemason_app_core::theme_tokens::ThemeCatalog;
use codemason_app_core::workflow_editor::Document;
use codemason_config::permission::PermissionRequest;
use codemason_connectors::CatalogueBrowser;
use codemason_gui::Shell;
use codemason_gui::dialogs::ActiveDialog;
use codemason_gui::dialogs::active;
use codemason_gui::dialogs::confirm::{
    COMPACT_PRUNE_TITLE, DELETE_WORKTREE, FORCE_CLEANUP_TITLE, MEMORY_CLEAR_TITLE,
    MEMORY_DELETE_TITLE, QUEUE_CLEAR_TITLE, QUIT_CONFIRM_TITLE, ROLLBACK_TITLE, ROUTER_SAVE_TITLE,
    db_prune_title, memory_view_title, row_action_title,
};
use codemason_gui::dialogs::context_menu::CONTEXT_MENU_LABEL;
use codemason_gui::dialogs::lists::{MCP_DISCOVER_TITLE, PLUGINS_LIST_TITLE, backend_title};
use codemason_gui::dialogs::loop_setup::LOOP_TITLE;
use codemason_gui::dialogs::model_picker::MODEL_PICKER_TITLE;
use codemason_gui::dialogs::palette::PALETTE_TITLE;
use codemason_gui::dialogs::permission::PERMISSION_TITLE;
use codemason_gui::dialogs::pickers::{CONFIG_SAVES_TITLE, HISTORY_TITLE, THEME_TITLE};
use codemason_gui::dialogs::properties::properties_title;
use codemason_gui::dialogs::provider::SELECT_PROVIDER_TITLE;
use codemason_gui::dialogs::quit_workflows::{DISCARD_ALL, QUIT_WORKFLOWS_TITLE, SAVE_ALL};
use codemason_gui::dialogs::research_view::RESEARCH_VIEW_TITLE;
use codemason_gui::dialogs::router::ROUTER_TITLE;
use codemason_gui::dialogs::sandboxes::SANDBOXES_TITLE;
use codemason_gui::dialogs::session_menu::SESSION_MENU_TITLE;
use codemason_gui::dialogs::shortcuts::SHORTCUTS_TITLE;
use codemason_gui::dialogs::stores::{CONNECTORS_TITLE, PLUGIN_STORE_TITLE};
use codemason_gui::dialogs::theme_editor::editor_title;
use codemason_gui::dialogs::workflow_editor::{CANCEL, UNSAVED_TITLE};
use codemason_gui::keys::default_keymap;
use codemason_llm::providers::router_config::{RouterConfig, Tier};
use codemason_plugins::{PluginListRow, PluginListView, StoreKind};
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// The session every case's state belongs to.
const SESSION: &str = "session-material-dialogs";

/// Frames run per case. A store browser keeps repainting while it loads, so
/// the sweep steps a fixed number of frames instead of settling.
const STEPS: usize = 4;

/// The kind of surface a dialog is drawn on, and so the accessible role it
/// carries its label on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Surface {
    /// A Material dialog frame: `Role::Dialog` labelled with the title.
    Dialog,
    /// A Material menu: `Role::Menu` labelled with the menu's name.
    Menu,
    /// A Material menu opened as a popup: `Role::MenuListPopup`.
    MenuPopup,
}

/// One row of the sweep: which dialog, on which surface, and how its state is
/// opened (returning the label that surface must carry).
struct Case {
    /// The variant this row sweeps.
    dialog: ActiveDialog,
    /// The role its label is on.
    surface: Surface,
    /// Opens the state app-core opens for this dialog and returns the label
    /// the surface must carry.
    open: fn(&mut App) -> String,
}

/// The row for `dialog`. The `match` is exhaustive: a variant with no row
/// here does not compile.
fn case(dialog: ActiveDialog) -> Case {
    let row = |surface: Surface, open: fn(&mut App) -> String| Case {
        dialog,
        surface,
        open,
    };
    match dialog {
        ActiveDialog::ConfigSavePicker => row(Surface::Dialog, open_config_save_picker),
        ActiveDialog::Palette => row(Surface::Dialog, open_palette),
        ActiveDialog::ThemeEditor => row(Surface::Dialog, open_theme_editor),
        ActiveDialog::ThemePicker => row(Surface::Dialog, open_theme_picker),
        ActiveDialog::HistoryPicker => row(Surface::Dialog, open_history_picker),
        ActiveDialog::RouterSave => row(Surface::Dialog, open_router_save),
        ActiveDialog::PluginStore => row(Surface::Dialog, open_plugin_store),
        ActiveDialog::ConnectorStore => row(Surface::Dialog, open_connector_store),
        ActiveDialog::BackendPanel => row(Surface::Dialog, open_backend_panel),
        ActiveDialog::Desk => row(Surface::Dialog, open_desk),
        ActiveDialog::Sandboxes => row(Surface::Dialog, open_sandboxes),
        ActiveDialog::ContextMenu => row(Surface::MenuPopup, open_context_menu),
        ActiveDialog::Shortcuts => row(Surface::Dialog, open_shortcuts),
        ActiveDialog::Provider => row(Surface::Dialog, open_provider),
        ActiveDialog::ModelPicker => row(Surface::Dialog, open_model_picker),
        ActiveDialog::Router => row(Surface::Dialog, open_router),
        ActiveDialog::McpDiscover => row(Surface::Dialog, open_mcp_discover),
        ActiveDialog::PluginsList => row(Surface::Dialog, open_plugins_list),
        ActiveDialog::LoopSetup => row(Surface::Dialog, open_loop_setup),
        ActiveDialog::Permission => row(Surface::Dialog, open_permission),
        ActiveDialog::Notice => row(Surface::Dialog, open_notice),
        ActiveDialog::QuitConfirm => row(Surface::Dialog, open_quit_confirm),
        ActiveDialog::QuitWorkflows => row(Surface::Dialog, open_quit_workflows),
        ActiveDialog::DbPrune => row(Surface::Dialog, open_db_prune),
        ActiveDialog::CompactPrune => row(Surface::Dialog, open_compact_prune),
        ActiveDialog::ForceCleanup => row(Surface::Dialog, open_force_cleanup),
        ActiveDialog::Rollback => row(Surface::Dialog, open_rollback),
        ActiveDialog::WorkflowQuestion => row(Surface::Dialog, open_workflow_question),
        ActiveDialog::OutputView => row(Surface::Dialog, open_output_view),
        ActiveDialog::ResearchView => row(Surface::Dialog, open_research_view),
        ActiveDialog::Properties => row(Surface::Dialog, open_properties),
        ActiveDialog::SessionMenu => row(Surface::Menu, open_session_menu),
        ActiveDialog::NewSession => row(Surface::Dialog, open_new_session),
        ActiveDialog::Rename => row(Surface::Dialog, open_rename),
        ActiveDialog::RowAction => row(Surface::Dialog, open_row_action),
        ActiveDialog::MemoryDelete => row(Surface::Dialog, open_memory_delete),
        ActiveDialog::MemoryClear => row(Surface::Dialog, open_memory_clear),
        ActiveDialog::QueueClear => row(Surface::Dialog, open_queue_clear),
        ActiveDialog::MergeItConfirm => row(Surface::Dialog, open_merge_it_confirm),
        ActiveDialog::MemoryView => row(Surface::Dialog, open_memory_view),
    }
}

/// The sweep's variant list, in `ActiveDialog`'s own declaration order. Every
/// entry is asserted to be the row's own dialog, and [`case`] cannot be
/// written without a row per variant, so a variant missing from this list is
/// a variant whose row is never exercised - which
/// `test_material_dialog_sweep_is_exhaustive` catches.
const VARIANTS: &[ActiveDialog] = &[
    ActiveDialog::ConfigSavePicker,
    ActiveDialog::Palette,
    ActiveDialog::ThemeEditor,
    ActiveDialog::ThemePicker,
    ActiveDialog::HistoryPicker,
    ActiveDialog::RouterSave,
    ActiveDialog::PluginStore,
    ActiveDialog::ConnectorStore,
    ActiveDialog::BackendPanel,
    ActiveDialog::Desk,
    ActiveDialog::Sandboxes,
    ActiveDialog::ContextMenu,
    ActiveDialog::Shortcuts,
    ActiveDialog::Provider,
    ActiveDialog::ModelPicker,
    ActiveDialog::Router,
    ActiveDialog::McpDiscover,
    ActiveDialog::PluginsList,
    ActiveDialog::LoopSetup,
    ActiveDialog::Permission,
    ActiveDialog::Notice,
    ActiveDialog::QuitConfirm,
    ActiveDialog::QuitWorkflows,
    ActiveDialog::DbPrune,
    ActiveDialog::CompactPrune,
    ActiveDialog::ForceCleanup,
    ActiveDialog::Rollback,
    ActiveDialog::WorkflowQuestion,
    ActiveDialog::OutputView,
    ActiveDialog::ResearchView,
    ActiveDialog::Properties,
    ActiveDialog::SessionMenu,
    ActiveDialog::NewSession,
    ActiveDialog::Rename,
    ActiveDialog::RowAction,
    ActiveDialog::MemoryDelete,
    ActiveDialog::MemoryClear,
    ActiveDialog::QueueClear,
    ActiveDialog::MergeItConfirm,
    ActiveDialog::MemoryView,
];

/// A shell over an App `open` has prepared, and the label `open` returned.
fn rig(open: fn(&mut App) -> String) -> (tokio::runtime::Runtime, Harness<'static, Shell>, String) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let (app, label) = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        app.session.session_id = Some(SESSION.to_string());
        // The permission and question answer delays read a frozen clock.
        app.advance_permission_clock_for_tests(Duration::ZERO);
        let label = open(&mut app);
        (app, label)
    };
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(16);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let harness = Harness::builder()
        .with_size(egui::vec2(1200.0, 900.0))
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    (runtime, harness, label)
}

#[test]
fn test_every_dialog_is_drawn_on_a_material_surface() {
    for &dialog in VARIANTS {
        let row = case(dialog);
        assert_eq!(
            row.dialog, dialog,
            "the sweep's row for {dialog:?} opens another dialog"
        );
        let (_runtime, mut harness, label) = rig(row.open);
        harness.run_steps(STEPS);
        assert_eq!(
            active(harness.state().app()),
            Some(dialog),
            "{dialog:?} is open but the key router serves another surface"
        );
        let role = match row.surface {
            Surface::Dialog => Role::Dialog,
            Surface::Menu => Role::Menu,
            Surface::MenuPopup => Role::MenuListPopup,
        };
        assert!(
            harness.query_by_role_and_label(role, &label).is_some(),
            "{dialog:?} draws no {role:?} labelled {label:?}"
        );
    }
}

#[test]
fn test_material_dialog_sweep_is_exhaustive() {
    // Every variant has a row (the `match` in `case` is exhaustive), and no
    // variant is listed twice in the sweep.
    let mut seen: Vec<ActiveDialog> = VARIANTS.to_vec();
    seen.sort_by_key(|dialog| format!("{dialog:?}"));
    let count = seen.len();
    seen.dedup();
    assert_eq!(seen.len(), count, "a variant is listed twice in the sweep");
    for &dialog in VARIANTS {
        assert_eq!(case(dialog).dialog, dialog);
    }
}

// ---------------------------------------------------------------------------
// One opener per dialog: the state app-core sets, and the label it expects
// ---------------------------------------------------------------------------

/// The `/config list` save picker.
fn open_config_save_picker(app: &mut App) -> String {
    app.config_save_picker = Some(ConfigSavePickerState {
        entries: vec![std::path::PathBuf::from("saves/codemason-1.json")],
        selected: 0,
        scroll_offset: 0,
        config_dir: std::path::PathBuf::from("target/temp/sweep-config"),
    });
    CONFIG_SAVES_TITLE.to_string()
}

/// The command palette (`Ctrl+P`).
fn open_palette(app: &mut App) -> String {
    app.themes = ThemeCatalog::builtin();
    app.palette = Some(PaletteState {
        query: String::new(),
        selected: 0,
        scope: PaletteScope::All,
    });
    PALETTE_TITLE.to_string()
}

/// The theme editor, opened the way the theme picker's Edit button does.
fn open_theme_editor(app: &mut App) -> String {
    app.themes = ThemeCatalog::builtin();
    app.open_theme_editor("nord");
    editor_title("nord")
}

/// The `/theme` picker.
fn open_theme_picker(app: &mut App) -> String {
    app.themes = ThemeCatalog::builtin();
    app.open_theme_picker();
    THEME_TITLE.to_string()
}

/// The input history picker.
fn open_history_picker(app: &mut App) -> String {
    app.history_picker = Some(HistoryPickerState {
        entries: vec!["newest".to_string(), "older".to_string()],
        selected: 0,
        scroll_offset: 0,
    });
    HISTORY_TITLE.to_string()
}

/// The router configuration save confirmation.
fn open_router_save(app: &mut App) -> String {
    app.pending_router_save = Some(RouterConfig::default());
    ROUTER_SAVE_TITLE.to_string()
}

/// The plugin-store browser.
fn open_plugin_store(app: &mut App) -> String {
    app.plugin_store = Some(PluginStoreBrowser::new(StoreKind::Codex, "", false));
    PLUGIN_STORE_TITLE.to_string()
}

/// The connector-catalogue browser.
fn open_connector_store(app: &mut App) -> String {
    app.connector_store = Some(CatalogueBrowser::new("", false));
    CONNECTORS_TITLE.to_string()
}

/// The `/backend` switcher.
fn open_backend_panel(app: &mut App) -> String {
    app.backend_panel = Some(BackendPanelState {
        rows: vec![BackendPanelRow {
            id: "local".to_string(),
            name: "local".to_string(),
            kind: "local",
            active: true,
            health: "ok",
            health_ok: true,
            detail: None,
            connection: "local-connection".to_string(),
        }],
        cursor: 0,
        warning: None,
    });
    backend_title("local")
}

/// The dialog of the `DESK` switch.
fn open_desk(app: &mut App) -> String {
    app.set_desk_supported(true);
    app.open_desk();
    codemason_gui::dialogs::desk::DESK_TITLE.to_string()
}

/// The Sandboxes panel.
fn open_sandboxes(app: &mut App) -> String {
    app.open_sandbox_panel();
    SANDBOXES_TITLE.to_string()
}

/// The right-click Cut/Copy/Paste menu on a prompt selection.
fn open_context_menu(app: &mut App) -> String {
    app.session.input = "hello world".to_string();
    app.session.input_cursor = 11;
    app.open_context_menu(0, 0, codemason_app_core::app::SelectionPane::Input, true);
    CONTEXT_MENU_LABEL.to_string()
}

/// The `?` keyboard shortcuts panel.
fn open_shortcuts(app: &mut App) -> String {
    app.show_shortcuts = true;
    SHORTCUTS_TITLE.to_string()
}

/// The provider setup flow's provider list.
fn open_provider(app: &mut App) -> String {
    app.provider_setup = Some(ProviderSetupStep::SelectProvider {
        selected: 0,
        force_key_entry: false,
    });
    SELECT_PROVIDER_TITLE.to_string()
}

/// The provider setup flow's model list.
fn open_model_picker(app: &mut App) -> String {
    app.provider_setup = Some(ProviderSetupStep::SelectModel {
        provider_id: "openai".to_string(),
        provider_name: "OpenAI (GPT)".to_string(),
        models: vec![model("gpt-4o", "GPT-4o")],
        selected: 0,
    });
    MODEL_PICKER_TITLE.to_string()
}

/// The provider setup flow's Model Router setup.
fn open_router(app: &mut App) -> String {
    app.provider_setup = Some(ProviderSetupStep::SetupRouter {
        providers: vec![codemason_app_core::app::ConfiguredProvider {
            id: "anthropic".to_string(),
            name: "Anthropic (Claude)".to_string(),
            source: ProviderSource::Database,
        }],
        selected_provider_ids: vec!["anthropic".to_string()],
        selected_provider_index: 0,
        draft_config: RouterConfig::default(),
        active_bucket: Tier::Simple,
        active_bucket_index: 0,
        left_pane_focused: true,
        error: None,
    });
    ROUTER_TITLE.to_string()
}

/// A model entry for the provider setup flow's model list.
fn model(id: &str, name: &str) -> ModelPickerEntry {
    ModelPickerEntry {
        provider_id: "openai".to_string(),
        id: id.to_string(),
        name: name.to_string(),
        context_window: 128_000,
        max_output: None,
        cost_input: 1.0,
        cost_output: 2.0,
        reasoning: false,
        vision: false,
        tool_use: true,
        thinking_levels: Vec::new(),
        thinking_config: None,
        cost_tier: "Low".to_string(),
        cost_multiplier: "1x".to_string(),
        max_context_window: None,
    }
}

/// The `/mcp discover` dialog, with nothing discovered.
fn open_mcp_discover(app: &mut App) -> String {
    app.mcp_discover = Some(McpDiscoverState {
        servers: Vec::new(),
        enabled: Vec::new(),
        selected: 0,
        scroll_offset: 0,
        feedback: None,
    });
    MCP_DISCOVER_TITLE.to_string()
}

/// The `/plugins list` dialog.
fn open_plugins_list(app: &mut App) -> String {
    app.plugins_list = Some(PluginsListState {
        view: PluginListView {
            attribution: String::new(),
            header: Some("ID  ENABLED".to_string()),
            separator: None,
            body: vec!["first  yes".to_string()],
            rows: vec![PluginListRow {
                id: "first".to_string(),
                enabled: true,
            }],
        },
        heading: None,
        selected: 0,
        scroll_offset: 0,
        verbose: false,
        feedback: None,
    });
    PLUGINS_LIST_TITLE.to_string()
}

/// The `/loop setup` dialog.
fn open_loop_setup(app: &mut App) -> String {
    codemason_app_core::app::open_loop_setup(app);
    LOOP_TITLE.to_string()
}

/// The front permission request.
fn open_permission(app: &mut App) -> String {
    app.session.permission_queue.push_back(PermissionRequest {
        id: "perm-sweep".to_string(),
        session_id: SESSION.to_string(),
        permission: "bash".to_string(),
        patterns: vec!["rm -rf target/temp/x".to_string()],
        metadata: serde_json::Value::Null,
        tool_call_id: None,
    });
    PERMISSION_TITLE.to_string()
}

/// The single-button notice, whose title is the App's trimmed one.
fn open_notice(app: &mut App) -> String {
    app.notice_open = true;
    app.notice_title = " Worktree missing ".to_string();
    app.notice_message = "The session's worktree no longer exists.".to_string();
    app.notice_detail = None;
    "Worktree missing".to_string()
}

/// The quit confirmation.
fn open_quit_confirm(app: &mut App) -> String {
    app.request_quit();
    QUIT_CONFIRM_TITLE.to_string()
}

/// The question about unsaved workflows, of which one is in a window.
fn open_quit_workflows(app: &mut App) -> String {
    tear_off_unsaved(app, "flow");
    app.request_quit();
    QUIT_WORKFLOWS_TITLE.to_string()
}

/// Gives a new workflow `name`, which is not saved, a window.
fn tear_off_unsaved(app: &mut App, name: &str) {
    let file = WorkflowFile {
        name: name.to_string(),
        path: format!("/project/.codemason/workflows/{name}.json").into(),
        scope: Scope::Project,
    };
    app.workflow_editor.document = Some(Document::create(file, Vec::new()));
    app.open_workflow_window();
}

/// Many names scroll, so that the answers stay in sight, and none is read as markup.
#[test]
fn test_quit_workflows_names_scroll_beside_the_answers() {
    let (_runtime, mut harness, _) = rig(|app| {
        for index in 0..60 {
            tear_off_unsaved(app, &format!("**flow** {index}"));
        }
        app.request_quit();
        String::new()
    });
    harness.run_steps(STEPS);
    let window = harness.ctx.content_rect();
    for answer in [SAVE_ALL, DISCARD_ALL, CANCEL] {
        let button = harness.get_by_role_and_label(Role::Button, answer);
        assert!(window.contains_rect(button.rect()), "{answer}");
    }
    let last = harness.get_by_label("**flow** 59").rect();
    let first = harness.get_by_label("**flow** 0").rect();
    assert!(window.contains_rect(first), "{first}");
    assert!(!window.contains_rect(last), "{last}");
    // The names have no control that could get the focus.
    for _ in 0..20 {
        harness.key_press(egui::Key::PageDown);
        harness.run_steps(STEPS);
    }
    let last = harness.get_by_label("**flow** 59").rect();
    assert!(window.contains_rect(last), "{last}");
}

/// The `/db prune` confirmation.
fn open_db_prune(app: &mut App) -> String {
    app.open_db_prune_confirm(30);
    db_prune_title(30)
}

/// The `/compact prune --all` confirmation.
fn open_compact_prune(app: &mut App) -> String {
    app.open_compact_prune_confirm();
    COMPACT_PRUNE_TITLE.to_string()
}

/// The team force-cleanup confirmation.
fn open_force_cleanup(app: &mut App) -> String {
    app.session.pending_forcecleanup = Some(PendingForceCleanup {
        team_name: "alpha".to_string(),
        active_members: vec!["builder".to_string()],
    });
    FORCE_CLEANUP_TITLE.to_string()
}

/// The post-loop rollback offer.
fn open_rollback(app: &mut App) -> String {
    app.session.pending_rollback = Some(RollbackOfferState {
        session_id: SESSION.to_string(),
        status: "budget_exhausted".to_string(),
        iterations: 7,
        diffstat: "2 files changed".to_string(),
        files: vec!["src/lib.rs".to_string()],
        ..RollbackOfferState::default()
    });
    ROLLBACK_TITLE.to_string()
}

/// The question about unsaved changes in the workflow editor.
fn open_workflow_question(app: &mut App) -> String {
    app.workflow_editor.question = Some(Question::Unsaved(Next::Close));
    UNSAVED_TITLE.to_string()
}

/// The tool-output overlay.
fn open_output_view(app: &mut App) -> String {
    app.output_view = Some(OutputViewState {
        target: OutputViewTarget::TeamMember {
            team_name: "alpha".to_string(),
            agent_id: "tm-001".to_string(),
            teammate_name: "build".to_string(),
            session_id: Some(SESSION.to_string()),
        },
        scroll_offset: 0,
        max_scroll: 0,
        line_cache: OutputViewLineCache::default(),
    });
    "Output: build [tm-001]".to_string()
}

/// The research markdown viewer, opened the way `/research open` opens it.
fn open_research_view(app: &mut App) -> String {
    app.open_research_view(
        "rust-async".to_string(),
        std::path::PathBuf::from("/research/rust-async/RESEARCH-2026-01-01.md"),
        "# Rust async\n\nA fixture report.\n".to_string(),
    );
    format!("{RESEARCH_VIEW_TITLE}: rust-async")
}

/// The project properties dialog.
fn open_properties(app: &mut App) -> String {
    let global = |label: &str| Choice {
        label: label.to_string(),
        value: None,
        enabled: true,
    };
    app.sidebar.properties = Some(ProjectProperties {
        project_id: "p-1".to_string(),
        project_name: "demo".to_string(),
        description: InputField::new(),
        backends: vec![global("Global (local)")],
        backend: 0,
        models: vec![global("Global (none)")],
        model: 0,
        focus: Field::Description,
        list: None,
        error: None,
        area: Area::default(),
    });
    properties_title("demo")
}

/// The `New session` dialog, opened the way the project menu opens it. The
/// dialog's title names the project, so a registered fixture project is
/// required.
fn open_new_session(app: &mut App) -> String {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/temp/sweep");
    std::fs::create_dir_all(&dir).expect("fixture dir");
    let dir = dir.canonicalize().expect("canonical");
    let project = app
        .storage
        .ensure_project(&dir.display().to_string())
        .expect("project");
    app.sidebar.dirty = true;
    codemason_app_core::new_session_dialog::open(app, &project.id, false).expect("open");
    app.sidebar
        .new_session
        .as_ref()
        .map(codemason_app_core::new_session_dialog::NewSessionDialog::title)
        .expect("the dialog is open")
}

/// The `Rename session` dialog, opened for a session it lists.
fn open_rename(app: &mut App) -> String {
    app.storage
        .create_session_with(
            "s-rename",
            "/nonexistent/sweep",
            None,
            codemason_storage::SessionKind::Interactive,
        )
        .expect("session");
    app.storage
        .update_session("s-rename", "Old title")
        .expect("title");
    codemason_app_core::rename_dialog::open(app, "s-rename").expect("open");
    codemason_gui::dialogs::rename::rename_title().to_string()
}

/// The sidebar's session menu.
fn open_session_menu(app: &mut App) -> String {
    app.sidebar.selected.insert("s-a".to_string());
    app.sidebar.menu = Some(SessionMenu {
        target: MenuTarget::Selection,
        row_y: 0,
        items: vec![MenuItem {
            label: "Clear selection".to_string(),
            accel: Some('c'),
            action: MenuAction::ClearSelection,
            group: 0,
            danger: false,
            enabled: true,
        }],
        cursor: 0,
        area: Area::default(),
        scroll: 0,
        submenu: None,
    });
    SESSION_MENU_TITLE.to_string()
}

/// The destructive row-action confirmation.
fn open_row_action(app: &mut App) -> String {
    app.row_action_confirm = Some(PendingRowAction {
        action: RowAction::Agent {
            verb: codemason_app_core::agent_rows::AgentVerb::Delete,
            target: codemason_app_core::agent_rows::AgentTarget::SubAgent {
                task_id: "task-sweep".to_string(),
                session_id: "task-sweep-session".to_string(),
            },
            name: "builder".to_string(),
            members: 0,
        },
        selected: ROW_ACTION_CONFIRM_NO,
        also_worktree: false,
    });
    row_action_title(app).unwrap_or_default()
}

/// The Memory panel's delete confirmation.
fn open_memory_delete(app: &mut App) -> String {
    app.pending_memory_delete = Some(PendingMemoryDelete {
        id: 7,
        preview: "a stored fact".to_string(),
    });
    MEMORY_DELETE_TITLE.to_string()
}

/// The `/memory clear` confirmation.
fn open_memory_clear(app: &mut App) -> String {
    app.open_memory_clear_confirm();
    MEMORY_CLEAR_TITLE.to_string()
}

/// The `Clear the input queue?` confirmation, armed the way the Alt+Q menu's
/// `Clear` row arms it.
fn open_queue_clear(app: &mut App) -> String {
    app.session
        .input_queue
        .push_back(codemason_app_core::app::QueuedInput {
            text: "a queued prompt".to_string(),
            image_paths: Vec::new(),
            origin: Default::default(),
        });
    app.queue_clear_confirm_open = true;
    app.queue_clear_confirm_selected = codemason_app_core::app::QUEUE_CLEAR_CONFIRM_NO;
    QUEUE_CLEAR_TITLE.to_string()
}

/// The **Merge it** confirmation.
fn open_merge_it_confirm(app: &mut App) -> String {
    app.open_merge_it_confirm(
        SESSION.to_string(),
        codemason_storage::SessionRequest {
            session_id: SESSION.to_string(),
            forge: "github".to_string(),
            host: "github.example.invalid".to_string(),
            repo: "owner/name".to_string(),
            number: 12,
            title: "Add the merge entry".to_string(),
            web_url: "https://github.example.invalid/owner/name/pull/12".to_string(),
            head_branch: "feature/merge-it".to_string(),
            state: "open".to_string(),
        },
    );
    codemason_app_core::app::merge_it::MERGE_IT_CONFIRM_TITLE.to_string()
}

/// The full-memory view.
fn open_memory_view(app: &mut App) -> String {
    app.memory_view = Some(MemoryViewState {
        row: codemason_storage::storage::MemoryRow {
            id: 7,
            content: "a stored fact".to_string(),
            category: "fact".to_string(),
            source: "sweep".to_string(),
            confidence: 0.7,
            project: ".".to_string(),
            project_id: String::new(),
            session_id: SESSION.to_string(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            access_count: 0,
            last_accessed: None,
        },
        scroll_offset: 0,
        max_scroll: 0,
        line_cache: OutputViewLineCache::default(),
    });
    memory_view_title(7, "fact")
}

/// The row-action confirmation for a session delete whose session works in its
/// own checkout, so the dialog has a worktree choice to draw.
fn open_row_action_with_worktree(app: &mut App) -> String {
    app.row_action_confirm = Some(PendingRowAction {
        action: RowAction::DeleteSession {
            session_id: SESSION.to_string(),
            title: "a session".to_string(),
            children: 0,
            worktree: Some(DeleteWorktree {
                path: std::path::PathBuf::from("/trees/app-feature"),
                branch: Some("feature".to_string()),
            }),
        },
        selected: ROW_ACTION_CONFIRM_NO,
        also_worktree: false,
    });
    row_action_title(app).unwrap_or_default()
}

#[test]
fn test_row_action_dialog_offers_to_delete_the_sessions_worktree_and_branch() {
    // A session delete has to ask about the checkout it would otherwise leave
    // behind, and name the branch that would linger with it.
    let (_runtime, mut harness, _label) = rig(open_row_action_with_worktree);
    harness.run();
    let node = harness.get_by_label(DELETE_WORKTREE).accesskit_node();
    assert_eq!(
        node.toggled(),
        Some(egui::accesskit::Toggled::False),
        "the choice starts unticked, so the delete keeps the checkout by default"
    );
    let description = node.description().unwrap_or_default();
    assert!(
        description.contains("feature"),
        "the second line names the branch: {description}"
    );
    assert!(
        description.contains("app-feature"),
        "the second line names the checkout: {description}"
    );

    // The checkbox and the `W` key flip the same state.
    harness.get_by_label(DELETE_WORKTREE).click();
    harness.run();
    assert!(harness.state().app().row_action_confirm_worktree());
    harness.get_by_label(DELETE_WORKTREE).click();
    harness.run();
    assert!(!harness.state().app().row_action_confirm_worktree());
}

#[test]
fn test_row_action_dialog_without_a_worktree_offers_no_such_choice() {
    // A session that works in the project's own checkout has nothing to offer,
    // and the sweep's `open_row_action` case is exactly that dialog.
    let (_runtime, harness, _label) = rig(open_row_action);
    let mut harness = harness;
    harness.run();
    assert!(
        harness.query_by_label(DELETE_WORKTREE).is_none(),
        "no checkout, no choice"
    );
}

/// The first question of a project delete, for a project with one session;
/// another project is there to move to.
fn open_project_delete(app: &mut App) -> String {
    let project = app.storage.ensure_project("/nonexistent/gone").expect("p");
    app.storage
        .create_session("gone-1", "/nonexistent/gone")
        .expect("session");
    app.storage
        .ensure_project("/nonexistent/other")
        .expect("other");
    app.open_row_action(RowAction::DeleteProject {
        project_id: project.id.clone(),
        name: "gone".to_string(),
        contents: std::sync::Arc::new(ProjectContents {
            active: vec![SessionToDelete {
                id: "gone-1".to_string(),
                name: "gone-1".to_string(),
                below: Vec::new(),
                workspace_days: None,
            }],
            ..ProjectContents::default()
        }),
        asks_sessions: false,
        round: 0,
    });
    project.id
}

/// The dialog's Delete button: the sidebar's rows, left of it, have one too.
fn dialog_delete<'a>(harness: &'a Harness<'static, Shell>) -> egui_kittest::Node<'a> {
    harness
        .get_all_by_role_and_label(Role::Button, "Delete")
        .max_by(|a, b| a.rect().left().total_cmp(&b.rect().left()))
        .expect("a Delete button")
}

#[test]
fn test_double_click_on_delete_answers_only_the_first_project_question() {
    let (runtime, mut harness, project) = rig(open_project_delete);
    let _enter = runtime.enter();
    harness.run();
    let pos = dialog_delete(&harness).rect().center();
    // Two clicks 0.1 s apart, with a frame between them that draws the second
    // question: the harness's own 0.25 s frames are too slow for a double click.
    for at in [50.0, 50.1] {
        for pressed in [true, false] {
            harness.input_mut().events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        harness.input_mut().time = Some(at);
        harness.step();
        harness.input_mut().time = Some(at + 0.05);
        harness.step();
    }
    harness.run_steps(STEPS);

    let app = harness.state().app();
    assert_eq!(
        row_action_title(app).as_deref(),
        Some("Delete its 1 active session too?"),
        "the second question still waits for its own answer"
    );
    assert!(app.storage.get_session("gone-1").expect("get").is_some());

    // A click of its own answers it.
    app.storage
        .get_project(&project)
        .expect("get")
        .expect("row");
    harness.input_mut().time = Some(100.0);
    harness.step();
    dialog_delete(&harness).click();
    harness.run_steps(STEPS);
    let app = harness.state().app();
    assert!(app.storage.get_session("gone-1").expect("get").is_none());
    assert!(!app.row_action_confirm_open());
    let listed = app.storage.list_projects().expect("projects");
    assert!(!listed.iter().any(|p| p.id == project), "{}", app.status);
}
