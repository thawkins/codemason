//! The window's modal dialogs, drawn over the App's modal state.
//!
//! # One dispatch
//!
//! app-core owns every dialog's state and decides what each key does
//! (`codemason_app_core::input::handle_key`). [`active`] asks the App which
//! dialog its key handling serves now, in `handle_key`'s own priority order,
//! and [`show`] draws that one dialog, so the dialog on screen is always the
//! one the keyboard reaches. A state this crate does not draw yet (or that
//! another panel draws, such as the queue menu) that `handle_key` serves
//! first hides the dialogs below it, as it takes their keys.
//!
//! # Acting
//!
//! A dialog never decides anything itself. A button sends the TUI key press
//! that does the same thing ([`send_key`]): the shell runs the queued presses
//! through `App::handle_key` after drawing ([`take_keys`]), so a click and a
//! key press take one path through app-core. A dialog may move its list's
//! highlight (the state a TUI arrow key moves) before sending Enter.
//!
//! # Keyboard
//!
//! While a dialog is open the App's input is locked (or, for the sidebar's
//! properties dialog and session menu, the prompt treats it as locked:
//! [`locks_prompt`]), so the key router gets [`crate::keys::Focus::Modal`]
//! from the prompt: every press goes to the App as in the TUI and egui never
//! sees it, except the typing and editing keys of a dialog's own text field
//! (the model filter). [`prepare`] runs before the
//! router for the dialogs that need it (the model picker's filtered list,
//! the provider and properties fields' paste, the run-cost banner's dismiss
//! rule). A closing dialog gives egui's keyboard focus back to the prompt,
//! so typing goes on there.
//!
//! The run-cost banner ([`banner`]) is not a modal: it is drawn above the
//! active dialog, if any.
//!
//! Dependencies: `codemason-app-core` (the App and its key types), `egui`
//! (`Modal`) and `craft-ui` (`ComboBox`).

pub mod about;
mod answer_guard;
pub mod banner;
pub mod cleanup;
pub mod cleanup_progress;
pub mod code_index;
pub mod command_confirm;
pub mod confirm;
pub mod context_menu;
pub mod desk;
pub mod diff_view;
pub mod dirs;
pub mod image_view;
pub mod job_notice;
pub mod lists;
pub mod loop_setup;
pub mod mcp_servers;
pub mod memory_edit;
pub mod model_picker;
pub mod new_session;
pub mod output_view;
mod overlay;
pub mod palette;
pub mod permission;
pub mod pickers;
pub mod progress;
pub mod properties;
pub mod provider;
pub mod quit_workflows;
pub mod rename;
pub mod research_alert;
pub mod research_collections;
pub mod research_comparison_tab;
pub mod research_create;
pub mod research_list;
pub mod research_plan;
pub mod research_review;
pub mod research_table_tab;
pub mod research_updates_tab;
pub mod research_view;
pub mod research_view_tabs;
pub mod review_it;
pub mod reviews;
pub mod router;
pub mod sandboxes;
pub mod scheduled;
pub mod scheduled_workflow;
pub mod session_menu;
pub mod shortcuts;
pub mod spec_coverage;
pub mod spec_create;
pub mod spec_implement;
pub mod stores;
pub mod swarm;
pub mod template;
pub mod theme_editor;
pub mod trust_folder;
pub mod websearch;
pub mod websearch_test;
pub mod which_key;
pub mod workflow_cancel;
pub mod workflow_editor;
pub mod wrap_it;

use codemason_app_core::app::{App, AppDialog};
use codemason_app_core::input_event::{Key, KeyInput, Modifiers};
use codemason_app_core::new_session_dialog;
use codemason_config::Config;
use egui::Id;

use self::overlay::Overlay;
use crate::material::text_field;
use crate::panels::prompt::prompt_id;
use crate::window_slot::window_slot;

pub(crate) use answer_guard::is_multiple_click;

/// The dialog the App's key handling serves now.
///
/// They are in the order in which `App::handle_key` serves them (`dispatch_key` in
/// `input_handler.rs`, then `input::handle_key` in `input.rs`, which calls the
/// sidebar's `handle_key` last): of several open ones, the least is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ActiveDialog {
    /// The quit confirmation (`App::quit_confirm_open`).
    QuitConfirm,
    /// The question about all workflows with unsaved changes, before quitting
    /// (`App::quit_workflows`).
    QuitWorkflows,
    /// The `/config list` save picker (`App::config_save_picker`).
    ConfigSavePicker,
    /// The command palette (`App::palette`).
    Palette,
    /// The theme editor (`App::theme_editor`), over the theme picker.
    ThemeEditor,
    /// The `/theme` picker (`App::theme_picker`).
    ThemePicker,
    /// The input history picker (`App::history_picker`).
    HistoryPicker,
    /// The destructive row-action confirmation (`App::row_action_confirm`).
    RowAction,
    /// The Memory panel's delete confirmation
    /// (`App::pending_memory_delete`).
    MemoryDelete,
    /// The router configuration save confirmation
    /// (`App::pending_router_save`).
    RouterSave,
    /// The plugin-store browser (`App::plugin_store`).
    PluginStore,
    /// The connector-catalogue browser (`App::connector_store`).
    ConnectorStore,
    /// The `/backend` switcher (`App::backend_panel`).
    BackendPanel,
    /// The dialog of the `DESK` switch (`App::desk_view`).
    Desk,
    /// The Sandboxes panel (`App::sandbox_panel`).
    Sandboxes,
    /// The right-click Cut/Copy/Paste menu (`App::context_menu`).
    ContextMenu,
    /// The `?` keyboard shortcuts panel (`App::show_shortcuts`).
    Shortcuts,
    /// The model lists of the provider setup flow
    /// (`ProviderSetupStep::SelectModel` and `SelectRouterModel`).
    ModelPicker,
    /// The Model Router setup of the provider setup flow
    /// (`ProviderSetupStep::SetupRouter`).
    Router,
    /// The provider setup flow (`App::provider_setup`), except its model
    /// lists.
    Provider,
    /// The `/mcp discover` dialog (`App::mcp_discover`).
    McpDiscover,
    /// The MCP management dialog (`App::mcp_manager`, spec `mcpmanage` FR-001).
    McpServers,
    /// The `/plugins list` dialog (`App::plugins_list`).
    PluginsList,
    /// The `/loop` setup dialog (`App::loop_setup`).
    LoopSetup,
    /// The single-button notice (`App::notice_open`).
    Notice,
    /// The `Clear the input queue?` confirmation
    /// (`App::queue_clear_confirm_open`).
    QueueClear,
    /// The `/memory clear` confirmation (`App::memory_clear_confirm_open`).
    MemoryClear,
    /// The `/db prune` confirmation (`App::db_prune_confirm_open`).
    DbPrune,
    /// The `/compact prune --all` confirmation
    /// (`App::compact_prune_confirm_open`).
    CompactPrune,
    /// The **Merge it** confirmation (`App::merge_it_confirm`).
    MergeItConfirm,
    /// The team force-cleanup confirmation
    /// (`session.pending_forcecleanup`).
    ForceCleanup,
    /// The post-loop rollback offer (`session.pending_rollback`).
    Rollback,
    /// The question of the workflow editor (`App::workflow_question`).
    WorkflowQuestion,
    /// The research markdown viewer (`App::research_view`), which
    /// `/research open` and the List dialog's **View** open.
    ResearchView,
    /// The full-memory view (`App::memory_view`).
    MemoryView,
    /// The tool-output overlay (`App::output_view`).
    OutputView,
    /// The project properties dialog (`sidebar.properties`).
    Properties,
    /// The sidebar's session menu (`sidebar.menu`).
    SessionMenu,
    /// The `New session` dialog (`sidebar.new_session`).
    NewSession,
    /// The `Rename session` dialog (`sidebar.rename`).
    Rename,
}

impl From<AppDialog> for ActiveDialog {
    fn from(dialog: AppDialog) -> Self {
        match dialog {
            AppDialog::QuitConfirm => Self::QuitConfirm,
            AppDialog::QuitWorkflows => Self::QuitWorkflows,
            AppDialog::ConfigSavePicker => Self::ConfigSavePicker,
            AppDialog::Palette => Self::Palette,
            AppDialog::ThemeEditor => Self::ThemeEditor,
            AppDialog::ThemePicker => Self::ThemePicker,
            AppDialog::HistoryPicker => Self::HistoryPicker,
            AppDialog::RowAction => Self::RowAction,
            AppDialog::MemoryDelete => Self::MemoryDelete,
            AppDialog::RouterSave => Self::RouterSave,
            AppDialog::PluginStore => Self::PluginStore,
            AppDialog::ConnectorStore => Self::ConnectorStore,
            AppDialog::BackendPanel => Self::BackendPanel,
            AppDialog::Desk => Self::Desk,
            AppDialog::Sandboxes => Self::Sandboxes,
            AppDialog::Shortcuts => Self::Shortcuts,
            AppDialog::ModelPicker => Self::ModelPicker,
            AppDialog::Router => Self::Router,
            AppDialog::Provider => Self::Provider,
            AppDialog::McpDiscover => Self::McpDiscover,
            AppDialog::McpServers => Self::McpServers,
            AppDialog::PluginsList => Self::PluginsList,
            AppDialog::LoopSetup => Self::LoopSetup,
            AppDialog::Notice => Self::Notice,
            AppDialog::MemoryClear => Self::MemoryClear,
            AppDialog::DbPrune => Self::DbPrune,
            AppDialog::CompactPrune => Self::CompactPrune,
            AppDialog::MergeItConfirm => Self::MergeItConfirm,
            AppDialog::WorkflowQuestion => Self::WorkflowQuestion,
            AppDialog::ResearchView => Self::ResearchView,
            AppDialog::MemoryView => Self::MemoryView,
            AppDialog::OutputView => Self::OutputView,
            AppDialog::Properties => Self::Properties,
            AppDialog::NewSession => Self::NewSession,
            AppDialog::Rename => Self::Rename,
        }
    }
}

/// Which dialog the App's key handling serves now, if this crate draws it.
///
/// It is made of [`app_dialog`], [`session_question`], the dialogs of the prompt
/// being drawn and the menu of the session list, in the order of [`ActiveDialog`]: a
/// modal state checked before a dialog takes its keys, so while one is set (drawn
/// elsewhere or not ported yet) the dialogs below it are not drawn.
///
/// # Arguments
///
/// * `app` - the App whose modal state is read.
///
/// # Returns
///
/// The dialog to draw, or `None` when no drawn dialog has the keyboard.
#[must_use]
pub fn active(app: &App) -> Option<ActiveDialog> {
    let menu = app.sidebar.menu.is_some();
    let candidates = [
        app_dialog(app),
        session_question(app),
        prompt_dialog(app),
        menu.then_some(ActiveDialog::SessionMenu),
    ];
    let first = candidates.into_iter().flatten().min()?;
    // The queue panel draws the queue entry panel and the queue menu, and the
    // prompt the slash and file completion menus. Each takes the keys of what is
    // served after it.
    let has_queue = app.queue_show_open || app.queue_menu_open;
    let has_completion = app.slash_menu.is_some() || app.file_menu.is_some();
    let is_hidden = (has_queue && first > ActiveDialog::Sandboxes)
        || (has_completion && first > ActiveDialog::WorkflowQuestion);
    (!is_hidden).then_some(first)
}

/// Whether the dialog in front is a question made of egui's own widgets that has the
/// keyboard to itself: one of the workflow editor, or the one about all workflows before
/// quitting. The shell routes no key to the App then, and draws no overlay over it.
///
/// # Arguments
///
/// * `app` - the App whose dialogs are read.
pub(crate) fn has_own_keyboard(app: &App) -> bool {
    matches!(
        active(app),
        Some(ActiveDialog::WorkflowQuestion | ActiveDialog::QuitWorkflows)
    )
}

/// Whether the current session waits for the answer to a permission request in the
/// window being drawn. Its card (`panels::permission_card`) is no dialog, but takes the
/// keys as one does.
pub(crate) fn asks_permission(app: &App) -> bool {
    !app.session.permission_queue.is_empty() && !app.is_shown_in_own_window()
}

/// The question of the current session: rollback offer or force-cleanup. It waits while
/// a permission is asked for, whose card gets the keys.
///
/// # Arguments
///
/// * `app` - the App whose current session is read.
///
/// # Returns
///
/// The question to draw, or `None`, also when the session is asked in a window of
/// its own and that is not the one being drawn.
#[must_use]
pub fn session_question(app: &App) -> Option<ActiveDialog> {
    if app.is_shown_in_own_window() || asks_permission(app) {
        return None;
    }
    if app.session.pending_forcecleanup.is_some() {
        return Some(ActiveDialog::ForceCleanup);
    }
    app.session
        .pending_rollback
        .is_some()
        .then_some(ActiveDialog::Rollback)
}

/// The dialog that belongs to the prompt being drawn, and stops no other window.
fn prompt_dialog(app: &App) -> Option<ActiveDialog> {
    if app.context_menu.is_some() {
        return Some(ActiveDialog::ContextMenu);
    }
    app.queue_clear_confirm_open
        .then_some(ActiveDialog::QueueClear)
}

/// The dialog that exists once in the app; the questions of a session do not hide it.
/// The menu of the session list is none.
///
/// # Arguments
///
/// * `app` - the App whose modal state is read.
///
/// # Returns
///
/// The one that the App serves first, or `None` when none is open.
#[must_use]
pub fn app_dialog(app: &App) -> Option<ActiveDialog> {
    app.open_dialogs().map(ActiveDialog::from).min()
}

/// Whether the prompt must give up the keyboard: an app-core modal locks
/// the input (`App::is_input_locked`), or the sidebar's properties dialog,
/// the session menu, the connector-catalogue browser, or the `/memory clear`
/// or `/db prune` confirmation is open. Those take
/// every key in app-core's `handle_key` without being input locks, so the
/// prompt treats them as locks too: the router forwards every key and the
/// prompt stops editing.
///
/// # Arguments
///
/// * `app` - the App whose modal state is read.
///
/// # Returns
///
/// `true` while the App, not the prompt, takes the keyboard.
#[must_use]
pub fn locks_prompt(app: &App) -> bool {
    app.is_prompt_held() || covers_prompt(app)
}

/// [`locks_prompt`] without the locks that have nothing to answer
/// (`App::is_prompt_held`), such as a compaction.
pub(crate) fn covers_prompt(app: &App) -> bool {
    app.has_dialog_over_prompt()
        || app.quit_confirm_open
        || app.sidebar.properties.is_some()
        || app.sidebar.menu.is_some()
        || app.sidebar.new_session.is_some()
        || app.sidebar.rename.is_some()
        || app.connector_store.is_some()
        || app.memory_clear_confirm_open
        || app.db_prune_confirm_open
        || app.compact_prune_confirm_open
}

/// Whether an overlay dialog of the GUI's own is in front of the window being drawn:
/// one that stops every window (`Overlay`), or one that only its window has: the
/// review of a research list, in the window of its session, and the coverage report
/// over a session map, in the window of the map.
///
/// Both the key router and the native-menu gate read this, so a new overlay cannot be
/// added to one and missed by the other (the Template dialog was missing from both,
/// audit GU-01/GU-06).
///
/// # Arguments
///
/// * `ctx` - the frame's context, whose memory holds the dialogs' state.
///
/// # Returns
///
/// `true` while any of those overlays is open.
#[must_use]
pub fn overlay_open(ctx: &egui::Context) -> bool {
    has_app_overlay(ctx) || research_review::is_open(ctx) || spec_coverage::is_open(ctx)
}

/// Whether an overlay is open that stops every window but the one that shows it.
pub(crate) fn has_app_overlay(ctx: &egui::Context) -> bool {
    Overlay::open(ctx).next().is_some()
}

/// Close the open overlays that are bound to the session they were opened for, without
/// doing anything.
pub(crate) fn close_bound_overlays(ctx: &egui::Context) {
    overlay::close_bound(ctx);
}

/// Whether a dialog of any kind is in front of the panes: one of app-core's
/// ([`active`]), a lock of the prompt, an overlay of the window
/// ([`overlay_open`]), or the menu of a fixed tab ([`crate::dock_tabs`]).
///
/// # Arguments
///
/// * `ctx` - the frame's context, whose memory holds the overlays' state.
/// * `app` - the App whose dialog state is read.
///
/// # Returns
///
/// `true` while the keys are not for the panes.
#[must_use]
pub fn is_in_front(ctx: &egui::Context, app: &App) -> bool {
    active(app).is_some()
        || asks_permission(app)
        || app.is_input_locked()
        || overlay_open(ctx)
        || crate::dock_tabs::open_menu(ctx).is_some()
}

/// Whether a dialog or a menu that takes every key is open, for which the menu of
/// a fixed tab gives way. The card of a permission counts, which takes the keys too. A lock with nothing to answer, such as a compaction,
/// is not one.
///
/// # Arguments
///
/// * `ctx` - the frame's context, whose memory holds the overlays' state.
/// * `app` - the App whose dialog state is read.
///
/// # Returns
///
/// `true` while the keys are for such a dialog.
pub(crate) fn replaces_tab_menu(ctx: &egui::Context, app: &App) -> bool {
    active(app).is_some()
        || asks_permission(app)
        || app.queue_menu_open
        || app.queue_show_open
        || overlay_open(ctx)
}

/// Whether what is in front of the main window also stops the panel windows
/// ([`crate::panel_windows`]): a dialog that stops every window
/// ([`blocks_other_windows`]).
///
/// The menu and the list of the input queue, and the question whether to clear it,
/// stop them too. The queue pane draws the first two, so [`active`] does not name
/// them, but they take every key.
///
/// # Arguments
///
/// * `ctx` - the frame's context, whose memory holds the overlays' state.
/// * `app` - the App whose dialog state is read.
///
/// # Returns
///
/// `true` while the panel windows can only be looked at.
#[must_use]
pub fn blocks_panel_windows(ctx: &egui::Context, app: &App) -> bool {
    blocks_other_windows(ctx, app)
        || app.queue_menu_open
        || app.queue_show_open
        || app.queue_clear_confirm_open
}

/// Whether a dialog is open that stops every window but the one that shows it. A
/// question about one session does not: it is asked in the window of that session,
/// and nothing in the others answers it. The menu of the session list is no dialog.
///
/// # Arguments
///
/// * `ctx` - the frame's context, whose memory holds the overlays' state.
/// * `app` - the App whose dialog state is read.
///
/// # Returns
///
/// `true` while the other windows can only be looked at.
#[must_use]
pub fn blocks_other_windows(ctx: &egui::Context, app: &App) -> bool {
    // The question of a workflow with a window is only seen here while that workflow is
    // entered. The one of the main tab stops all windows, also then.
    has_app_overlay(ctx) || app.has_app_dialog() || app.main_workflow_asks()
}

/// What is in front of the window being drawn, to tell whether a person has seen
/// it: a key or a click that was made before that must not answer it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Front {
    dialog: Option<ActiveDialog>,
    /// Which permission is asked for, or what a notice says, as one follows another.
    subject: Option<String>,
    overlays: Vec<Overlay>,
    /// Which research list is to be checked.
    review: Option<String>,
    /// Whether the coverage report is over the session map.
    has_coverage: bool,
}

impl Front {
    /// What is in front now, or `None` when nothing is.
    pub(crate) fn of(ctx: &egui::Context, app: &App) -> Option<Self> {
        let dialog = active_here(ctx, app);
        let subject = match dialog {
            Some(ActiveDialog::QuitWorkflows) => {
                app.quit_workflows().map(|it| it.number.to_string())
            }
            Some(ActiveDialog::Notice) => {
                Some(format!("{}\n{}", app.notice_title, app.notice_message))
            }
            None
            | Some(ActiveDialog::QuitConfirm)
            | Some(ActiveDialog::ConfigSavePicker)
            | Some(ActiveDialog::Palette)
            | Some(ActiveDialog::ThemeEditor)
            | Some(ActiveDialog::ThemePicker)
            | Some(ActiveDialog::HistoryPicker)
            | Some(ActiveDialog::RowAction)
            | Some(ActiveDialog::MemoryDelete)
            | Some(ActiveDialog::RouterSave)
            | Some(ActiveDialog::PluginStore)
            | Some(ActiveDialog::ConnectorStore)
            | Some(ActiveDialog::BackendPanel)
            | Some(ActiveDialog::Desk)
            | Some(ActiveDialog::Sandboxes)
            | Some(ActiveDialog::ContextMenu)
            | Some(ActiveDialog::Shortcuts)
            | Some(ActiveDialog::ModelPicker)
            | Some(ActiveDialog::Router)
            | Some(ActiveDialog::Provider)
            | Some(ActiveDialog::McpDiscover)
            | Some(ActiveDialog::McpServers)
            | Some(ActiveDialog::PluginsList)
            | Some(ActiveDialog::LoopSetup)
            | Some(ActiveDialog::QueueClear)
            | Some(ActiveDialog::MemoryClear)
            | Some(ActiveDialog::DbPrune)
            | Some(ActiveDialog::CompactPrune)
            | Some(ActiveDialog::MergeItConfirm)
            | Some(ActiveDialog::ForceCleanup)
            | Some(ActiveDialog::Rollback)
            | Some(ActiveDialog::WorkflowQuestion)
            | Some(ActiveDialog::ResearchView)
            | Some(ActiveDialog::MemoryView)
            | Some(ActiveDialog::OutputView)
            | Some(ActiveDialog::Properties)
            | Some(ActiveDialog::SessionMenu)
            | Some(ActiveDialog::NewSession)
            | Some(ActiveDialog::Rename) => None,
        };
        let front = Self {
            dialog,
            subject,
            overlays: Overlay::open(ctx).collect(),
            review: research_review::shown(ctx),
            has_coverage: spec_coverage::is_open(ctx),
        };
        let is_empty = dialog.is_none()
            && front.overlays.is_empty()
            && front.review.is_none()
            && !front.has_coverage;
        (!is_empty).then_some(front)
    }

    /// Whether a question of the session is in front.
    pub(crate) const fn is_question(&self) -> bool {
        matches!(
            self.dialog,
            Some(ActiveDialog::ForceCleanup | ActiveDialog::Rollback)
        )
    }
}

/// [`active`] for the window being drawn: the menu of a session is only in the one
/// where it was opened.
fn active_here(ctx: &egui::Context, app: &App) -> Option<ActiveDialog> {
    let has_menu = ctx.viewport_id() == session_menu::home(ctx);
    active(app).filter(|it| has_menu || *it != ActiveDialog::SessionMenu)
}

/// Draw the active dialog ([`active`]), if any.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose dialog state is drawn.
///
/// # Returns
///
/// `true` while a dialog is open.
pub fn show(ctx: &egui::Context, app: &mut App) -> bool {
    let dialog = active_here(ctx, app);
    let is_main = ctx.viewport_id() == egui::ViewportId::ROOT;
    // The editable value fields drawn from here on replace last frame's record,
    // which [`take_caret_presses`] reads while routing this frame's keys.
    crate::material::text_field::begin_value_frame(ctx);
    if dialog != Some(ActiveDialog::ModelPicker) {
        model_picker::reset(ctx);
    }
    if dialog != Some(ActiveDialog::Provider) {
        // Which secret field the reader opened is a reading choice for one
        // invocation of the flow: `provider::show` is not called while it is
        // closed, so a flag left behind would draw a newly entered token in
        // clear text when the same flow is opened again.
        provider::reset_reveal(ctx);
    }
    if dialog != Some(ActiveDialog::WorkflowQuestion) {
        workflow_editor::reset(ctx);
    }
    if dialog != Some(ActiveDialog::Desk) {
        desk::reset(ctx);
    }
    if dialog != Some(ActiveDialog::QuitWorkflows) {
        quit_workflows::reset(ctx);
    }
    if dialog != Some(ActiveDialog::QuitConfirm) {
        confirm::reset_quit(ctx);
    }
    if dialog != Some(ActiveDialog::RowAction) {
        confirm::reset_row_action(ctx);
    }
    if dialog != Some(ActiveDialog::OutputView) {
        output_view::reset(ctx);
    }
    if dialog != Some(ActiveDialog::ResearchView) {
        research_view::reset(ctx);
    }
    let open_slot = open_id(ctx);
    let was_open = ctx.data(|d| d.get_temp::<bool>(open_slot)).unwrap_or(false);
    let unfocused = ctx.memory(|m| {
        m.focused()
            .is_none_or(|id| id == model_picker::filter_field_id())
    });
    let holds_keys = dialog.is_some() || asks_permission(app);
    if !holds_keys
        && was_open
        && unfocused
        && !crate::panels::workflow_tab::keyboard::waits_for_keyboard(ctx)
    {
        // A closed dialog gives the keyboard back to the prompt, where the
        // TUI's keyboard always is. (The prompt lost it when the modal took
        // the input and the prompt stopped being editable.) The Workflow
        // tab takes it back itself, if it had it before.
        let prompt = prompt_id(ctx);
        ctx.memory_mut(|m| m.request_focus(prompt));
    }
    ctx.data_mut(|d| d.insert_temp(open_slot, holds_keys));
    // The model loading and download windows take no keys; they show
    // whenever their state is set, as in the TUI: once, so in the main window or
    // in the one that shows the dialog.
    let has_progress = is_main || app_dialog(app).is_some();
    let card_bottom = has_progress.then(|| progress::show(ctx, app)).flatten();
    // The run-cost banner is not a modal; it sits above everything. It is about
    // one session, so it is in the window of that.
    let has_banner = !app.is_shown_in_own_window() && banner::show(ctx, app, card_bottom);
    // These wait: they would cover the question, or take a click meant for it.
    // They come up by themselves, so they are in the main window.
    let has_own_keyboard = has_own_keyboard(app);
    let mut has_notice = has_banner;
    if is_main && !has_own_keyboard {
        has_notice |= research_alert::show(ctx, app);
        has_notice |= research_plan::show(ctx, app);
    }
    // This one is about one session, so it is in the window of that.
    if !has_own_keyboard {
        research_review::show(ctx, app);
    }
    // Last, as it waits for all of them.
    if is_main {
        job_notice::show(ctx, app, has_notice);
    }
    match dialog {
        Some(ActiveDialog::ConfigSavePicker) => pickers::show_config_saves(ctx, app),
        Some(ActiveDialog::Palette) => palette::show(ctx, app),
        Some(ActiveDialog::ThemeEditor) => theme_editor::show(ctx, app),
        Some(ActiveDialog::ThemePicker) => pickers::show_theme(ctx, app),
        Some(ActiveDialog::HistoryPicker) => pickers::show_history(ctx, app),
        Some(ActiveDialog::RouterSave) => confirm::show_router_save(ctx, app),
        Some(ActiveDialog::PluginStore) => stores::show_plugin_store(ctx, app),
        Some(ActiveDialog::ConnectorStore) => stores::show_connector_store(ctx, app),
        Some(ActiveDialog::BackendPanel) => lists::show_backend_panel(ctx, app),
        Some(ActiveDialog::Desk) => desk::show(ctx, app),
        Some(ActiveDialog::Sandboxes) => sandboxes::show(ctx, app),
        Some(ActiveDialog::ContextMenu) => context_menu::show(ctx, app),
        Some(ActiveDialog::Shortcuts) => shortcuts::show(ctx, app),
        Some(ActiveDialog::Provider) => provider::show(ctx, app),
        Some(ActiveDialog::ModelPicker) => model_picker::show(ctx, app),
        Some(ActiveDialog::Router) => router::show(ctx, app),
        Some(ActiveDialog::McpDiscover) => lists::show_mcp_discover(ctx, app),
        Some(ActiveDialog::McpServers) => mcp_servers::show(ctx, app),
        Some(ActiveDialog::PluginsList) => lists::show_plugins_list(ctx, app),
        Some(ActiveDialog::LoopSetup) => loop_setup::show(ctx, app),
        Some(ActiveDialog::Notice) => confirm::show_notice(ctx, app),
        Some(ActiveDialog::QuitConfirm) => confirm::show_quit(ctx, app),
        Some(ActiveDialog::QuitWorkflows) => quit_workflows::show(ctx, app),
        Some(ActiveDialog::DbPrune) => confirm::show_db_prune(ctx, app),
        Some(ActiveDialog::CompactPrune) => confirm::show_compact_prune(ctx, app),
        Some(ActiveDialog::ForceCleanup) => confirm::show_force_cleanup(ctx, app),
        Some(ActiveDialog::Rollback) => confirm::show_rollback(ctx, app),
        Some(ActiveDialog::WorkflowQuestion) => {
            let palette = crate::palette::palette_for(app, ctx);
            workflow_editor::show(ctx, app, &palette);
            true
        }
        Some(ActiveDialog::OutputView) => output_view::show(ctx, app),
        Some(ActiveDialog::ResearchView) => research_view::show(ctx, app),
        Some(ActiveDialog::Properties) => properties::show(ctx, app),
        Some(ActiveDialog::SessionMenu) => session_menu::show(ctx, app),
        Some(ActiveDialog::NewSession) => new_session::show(ctx, app),
        Some(ActiveDialog::Rename) => rename::show(ctx, app),
        Some(ActiveDialog::RowAction) => confirm::show_row_action(ctx, app),
        Some(ActiveDialog::MemoryDelete) => confirm::show_memory_delete(ctx, app),
        Some(ActiveDialog::MemoryClear) => confirm::show_memory_clear(ctx, app),
        Some(ActiveDialog::QueueClear) => confirm::show_queue_clear(ctx, app),
        Some(ActiveDialog::MergeItConfirm) => confirm::show_merge_it_confirm(ctx, app),
        Some(ActiveDialog::MemoryView) => confirm::show_memory_view(ctx, app),
        None => false,
    }
}

/// Let the active dialog handle this frame's input before the key router.
///
/// The model picker uses it so that, while its filter hides rows, Up and
/// Down move between the shown rows and Enter on an empty list does nothing
/// ([`model_picker::prepare`]); the provider and properties dialogs to paste
/// into their text fields ([`provider::prepare`],
/// [`properties::prepare`]). The run-cost banner, shown over any dialog,
/// applies its dismiss rule first ([`banner::prepare`]).
///
/// # Arguments
///
/// * `ctx` - the frame's context, before the router reads input.
/// * `app` - the App whose dialog state is read.
pub fn prepare(ctx: &egui::Context, app: &mut App) {
    // A text field's context menu takes Esc for itself, closing the menu without
    // closing the dialog behind it.
    text_field::close_menu_on_escape(ctx);
    if !app.is_shown_in_own_window() {
        banner::prepare(ctx, app);
    }
    // A bound dialog field applies this frame's typing while the dialog is
    // drawn, which runs after the router, so a key press that follows an edit
    // would otherwise reach the App's copy of the field a frame early. Such a
    // press is queued for after the draw instead ([`defer_keys_after_edit`]).
    //
    // Only the dialogs that bind an app-core field need it. Every other surface
    // - the prompt itself, and the overlays whose own widgets read
    // `key_pressed(Enter)` - keeps its presses in `input.events`, so an `Esc`
    // still reaches the router with the focus it was pressed under and an
    // overlay's `Enter` is not stolen before its widget draws.
    if binds_app_core_field(app) {
        defer_keys_after_edit(ctx);
    }
    // The provider dialog draws its fields as Material value fields, whose
    // caret the App holds, so a click there has to move that caret before any
    // of this frame's keys are routed ([`take_caret_presses`]).
    take_caret_presses(ctx, app);
    match active(app) {
        Some(ActiveDialog::ModelPicker) => model_picker::prepare(ctx, app),
        Some(ActiveDialog::Provider) => provider::prepare(ctx, app),
        Some(ActiveDialog::Properties) => properties::prepare(ctx, app),
        Some(ActiveDialog::NewSession) => new_session::prepare(ctx, app),
        Some(ActiveDialog::Rename) => rename::prepare(ctx, app),
        Some(ActiveDialog::LoopSetup) => loop_setup::prepare(ctx, app),
        Some(ActiveDialog::ContextMenu) => context_menu::prepare(ctx, app),
        Some(ActiveDialog::Palette) => palette::prepare(ctx),
        Some(ActiveDialog::Desk) => desk::prepare(ctx),
        Some(ActiveDialog::Sandboxes) => sandboxes::prepare(ctx),
        Some(ActiveDialog::ResearchView) => research_view::prepare(ctx),
        Some(ActiveDialog::RowAction) => confirm::prepare_row_action(ctx),
        Some(ActiveDialog::ConnectorStore) => {
            stores::prepare_connector_store(ctx, app);
            // The catalogue's search field is painted over an App-owned query,
            // not an egui editor, so a paste the server-address prompt did not
            // take travels the router as the characters it carries.
            if !ctx.text_edit_focused() {
                rewrite_pastes_as_text(ctx);
            }
        }
        Some(ActiveDialog::McpServers) => {
            // The MCP dialog's fields are painted over App-owned `InputField`s,
            // not egui editors, so a paste has to travel the router as the
            // characters it carries; otherwise Ctrl+V and the menu's Paste are
            // dropped on the floor.
            if !ctx.text_edit_focused() {
                rewrite_pastes_as_text(ctx);
            }
        }
        Some(ActiveDialog::PluginStore) => {
            // The plugin catalogue's painted search field, as the connector one.
            if !ctx.text_edit_focused() {
                rewrite_pastes_as_text(ctx);
            }
        }
        Some(
            ActiveDialog::ConfigSavePicker
            | ActiveDialog::ThemeEditor
            | ActiveDialog::ThemePicker
            | ActiveDialog::HistoryPicker
            | ActiveDialog::RouterSave
            | ActiveDialog::Router
            | ActiveDialog::BackendPanel
            | ActiveDialog::McpDiscover
            | ActiveDialog::PluginsList
            | ActiveDialog::OutputView
            | ActiveDialog::Shortcuts
            | ActiveDialog::Notice
            | ActiveDialog::QuitConfirm
            | ActiveDialog::QuitWorkflows
            | ActiveDialog::DbPrune
            | ActiveDialog::CompactPrune
            | ActiveDialog::ForceCleanup
            | ActiveDialog::Rollback
            | ActiveDialog::WorkflowQuestion
            | ActiveDialog::SessionMenu
            | ActiveDialog::MemoryDelete
            | ActiveDialog::MemoryClear
            | ActiveDialog::QueueClear
            | ActiveDialog::MergeItConfirm
            | ActiveDialog::MemoryView,
        )
        | None => {}
    }
}

/// Move the `Enter` or `Esc` that a field's edit precedes in this frame out of
/// `input`, into the queue [`take_keys`] drains after the draw.
///
/// A bound dialog field is an `egui` editor the dialog draws *after* the key
/// router has run, so a `Text`, `Paste` or `Cut` reaches the App's copy of the
/// field only when [`show`] writes it back - one frame later than the press
/// that follows it. An `Enter` in the same frame would then reach
/// `App::handle_key` first and confirm the value the dialog held *before* the
/// edit, saving the old text and closing. Queuing that press for after the draw
/// makes the confirm see what the reader typed, exactly as the prompt's own
/// `app_key_after_edit` split makes a submit follow the typing it precedes.
///
/// Only the settling presses move ([`is_dialog_act_key`]): navigation keeps its
/// place in the frame so a paste that follows a `Tab` still reaches the field
/// the `Tab` selected.
///
/// The press arrives through the same path a dialog button's press takes
/// ([`send_key`]), so it still reaches app-core once and in order.
///
/// # Arguments
///
/// * `ctx` - the frame's context, before the router reads input.
fn defer_keys_after_edit(ctx: &egui::Context) {
    let Some(at) = ctx.input(|input| app_key_after_edit(&input.events)) else {
        return;
    };
    let deferred = ctx.input_mut(|input| input.events.split_off(at));
    if deferred.is_empty() {
        return;
    }
    for event in deferred {
        if let Some(key) = crate::keys::to_key_input(&event) {
            send_key(ctx, key);
        }
    }
}

/// Whether the active dialog draws at least one field bound to an app-core
/// buffer, so this frame's typing reaches that buffer during the draw rather
/// than through the router ([`outlined_bound_field`]).
///
/// These are exactly the dialogs whose `prepare` hands the keyboard to egui's
/// own editor. Every other dialog either holds no editable field or edits a
/// `String` the App owns through its own key handler, whose presses must keep
/// their place in the frame.
///
/// # Arguments
///
/// * `app` - the App whose active dialog is read.
///
/// # Returns
///
/// `true` for the dialogs `Properties`, `New session`, `Rename` and `/loop`
/// setup, which bind app-core fields; `false` otherwise.
///
/// [`outlined_bound_field`]: crate::material::text_field::outlined_bound_field
fn binds_app_core_field(app: &App) -> bool {
    matches!(
        active(app),
        Some(
            ActiveDialog::Properties
                | ActiveDialog::NewSession
                | ActiveDialog::Rename
                | ActiveDialog::LoopSetup
        )
    )
}

/// Rewrite this frame's pastes as the text they hold, so they travel the router
/// as the characters they carry rather than being lost.
///
/// `egui` turns a paste chord into an [`egui::Event::Paste`], which is not a key
/// press, so `KeyRouter` never forwards it. As an [`egui::Event::Text`] the paste
/// is delivered as its characters in the place the frame holds it: the field
/// that has the keyboard at that point takes it, so a navigation key before it
/// has already moved the keyboard and one after it has not.
///
/// A paste while a bound field is being edited is the editor's own - egui
/// applies it at the caret and replaces the selection - so it is left alone to
/// avoid inserting it twice. Callers therefore test
/// [`egui::Context::text_edit_focused`] and only call this when no editor holds
/// the keyboard.
///
/// # Arguments
///
/// * `ctx` - the frame's context, before the router reads input.
pub(crate) fn rewrite_pastes_as_text(ctx: &egui::Context) {
    ctx.input_mut(|input| {
        for event in &mut input.events {
            if let egui::Event::Paste(text) = event {
                *event = egui::Event::Text(text.clone());
            }
        }
    });
}

/// Where in `events` the first settling key press follows an edit, or `None`
/// when no edit precedes one.
///
/// The rule is the prompt's own ([`crate::panels::prompt::app_key_after_edit`]):
/// an `Enter` or `Esc` that a `Text`, `Paste`, `Cut`, `Copy` or IME commit
/// precedes in the same frame takes effect on the frame *after* the edit, never
/// before it.
///
/// # Arguments
///
/// * `events` - this frame's input events, in order.
///
/// # Returns
///
/// The index of the first press to defer, or `None`.
fn app_key_after_edit(events: &[egui::Event]) -> Option<usize> {
    crate::keys::press_after_edit(events, is_dialog_act_key)
}

/// Whether `key` is a press a dialog acts on by settling the field it is
/// drawing - Enter to confirm, Esc to cancel - with no modifier that makes them
/// editing keys.
///
/// Navigation is deliberately left out. A `Tab` moves which field is being
/// edited rather than settling the one it left, so it must keep its place in the
/// frame: a `Paste`, `Tab`, `Paste` sequence has to hand the second paste to the
/// field the Tab selected. Deferring the `Tab` would leave the second paste with
/// the field the first paste went to.
///
/// # Arguments
///
/// * `key` - the press.
///
/// # Returns
///
/// `true` when the press confirms or cancels the dialog.
fn is_dialog_act_key(key: KeyInput) -> bool {
    !key.mods.alt && !key.mods.ctrl && !key.mods.cmd && matches!(key.key, Key::Enter | Key::Esc)
}

/// Move the caret of the value each press this frame landed on.
///
/// A press arrives in the same frame as the typing or paste beside it, but the
/// frame's keys are routed *before* the dialog is drawn. A bound editor only
/// takes the keyboard when it is drawn, which is too late: the character would
/// go to the field the App had active before the click. So the character a
/// press landed on is resolved here, against the box the field recorded when it
/// was drawn last frame ([`text_field::value_presses`]), and the App's own caret
/// and active field move first. The typing then reaches the field the pointer
/// chose, at the caret it chose, and the bound editor seeds its own caret from
/// the App when it draws.
///
/// Only the presses that arrived *before* any of this frame's keys move here
/// ([`ValuePress::after_key`]): a press that follows typing in the same frame is
/// applied by [`apply_deferred_caret_presses`] once the router has run, so the
/// typing ahead of it is edited where it was typed rather than at the caret the
/// pointer chose afterwards.
///
/// The provider dialog draws read-only value fields over the App's state rather
/// than bound editors, and follows the same path.
///
/// A press on a field nothing edits (a choice field) matches no label and
/// moves nothing.
///
/// # Arguments
///
/// * `ctx` - the frame's context, before the router reads input.
/// * `app` - the App whose dialog state is read and whose carets move.
fn take_caret_presses(ctx: &egui::Context, app: &mut App) {
    for press in text_field::value_presses(ctx) {
        // Presses that follow this frame's keys are the router's to precede.
        if press.after_key {
            continue;
        }
        apply_caret_press(app, &press);
    }
}

/// Move the caret of the value each press that arrived *after* this frame's keys
/// landed on.
///
/// `take_caret_presses` applies the presses that came first, before the router
/// so the typing that follows them lands at the caret they placed. A press that
/// came after the typing has to wait for it: the frame's keys are routed in one
/// batch, so moving the caret first would edit the text that was typed *before*
/// the click at the caret the click chose afterwards. The shell runs this
/// straight after the router and before the frame draws, so the pressed field is
/// drawn with its new caret in the same frame.
///
/// # Arguments
///
/// * `ctx` - the frame's context, after the router has read input.
/// * `app` - the App whose carets move.
pub fn apply_deferred_caret_presses(ctx: &egui::Context, app: &mut App) {
    for press in text_field::value_presses(ctx) {
        if !press.after_key {
            continue;
        }
        apply_caret_press(app, &press);
    }
}

/// Move the App caret of the value one press landed on.
///
/// # Arguments
///
/// * `app` - the App whose dialog state is read and whose carets move.
/// * `press` - the field the press hit and the character it landed on.
fn apply_caret_press(app: &mut App, press: &text_field::ValuePress) {
    let (label, index) = (press.label.as_str(), press.index);
    match active(app) {
        Some(ActiveDialog::NewSession) => {
            let field = match label {
                new_session::NAME_LABEL => Some(new_session_dialog::Field::Name),
                new_session::BRANCH_LABEL => Some(new_session_dialog::Field::Branch),
                _ => None,
            };
            if let Some(field) = field
                && let Some(dialog) = app.sidebar.new_session.as_mut()
            {
                dialog.focus_at(field, index);
            }
        }
        Some(ActiveDialog::Rename) => {
            if label == rename::NAME_LABEL
                && let Some(dialog) = app.sidebar.rename.as_mut()
            {
                dialog.set_caret(index);
            }
        }
        Some(ActiveDialog::Properties) => {
            if label == properties::DESCRIPTION_LABEL
                && let Some(dialog) = app.sidebar.properties.as_mut()
            {
                dialog.set_caret(index);
            }
        }
        Some(ActiveDialog::LoopSetup) => {
            if let Some(field) = loop_setup::field_for_label(label)
                && let Some(state) = app.loop_setup.as_mut()
            {
                state.focus_at(field, index);
            }
        }
        Some(ActiveDialog::Provider) => {
            if let Some(field) = provider::caret_field_for_label(app, label) {
                // A right-click on an inactive field makes that field the active
                // one, so the menu's Cut and Copy act on it; on the field already
                // active it keeps the selection the field's menu copies.
                if !press.secondary || !provider::field_active(app, field) {
                    app.provider_setup_set_caret(field, index);
                }
            }
        }
        Some(ActiveDialog::PluginStore) => {
            if label == stores::plugin::LOOK.search_placeholder {
                app.plugin_store_set_query_caret(index);
            }
        }
        Some(ActiveDialog::ConnectorStore) => {
            // The catalogue's search field, or the server-address prompt
            // drawn over it for a tenant-hosted connector.
            if label == stores::SERVER_ADDRESS {
                app.connector_url_prompt_set_caret(index);
            } else if label == stores::connector::LOOK.search_placeholder {
                app.connector_catalogue_set_query_caret(index);
            }
        }
        Some(
            ActiveDialog::ModelPicker
            | ActiveDialog::ConfigSavePicker
            | ActiveDialog::ThemeEditor
            | ActiveDialog::ThemePicker
            | ActiveDialog::HistoryPicker
            | ActiveDialog::RouterSave
            | ActiveDialog::Router
            | ActiveDialog::BackendPanel
            | ActiveDialog::McpDiscover
            | ActiveDialog::McpServers
            | ActiveDialog::PluginsList
            | ActiveDialog::OutputView
            | ActiveDialog::ResearchView
            | ActiveDialog::Shortcuts
            | ActiveDialog::Notice
            | ActiveDialog::QuitConfirm
            | ActiveDialog::QuitWorkflows
            | ActiveDialog::DbPrune
            | ActiveDialog::CompactPrune
            | ActiveDialog::ForceCleanup
            | ActiveDialog::Rollback
            | ActiveDialog::WorkflowQuestion
            | ActiveDialog::SessionMenu
            | ActiveDialog::RowAction
            | ActiveDialog::ContextMenu
            | ActiveDialog::Palette
            | ActiveDialog::Desk
            | ActiveDialog::Sandboxes
            | ActiveDialog::MemoryDelete
            | ActiveDialog::MemoryClear
            | ActiveDialog::QueueClear
            | ActiveDialog::MergeItConfirm
            | ActiveDialog::MemoryView,
        )
        | None => {}
    }
}

/// The egui memory slot of whether a dialog was open in this window last frame.
fn open_id(ctx: &egui::Context) -> Id {
    window_slot(ctx, Id::unique("codemason_dialog_open"))
}

/// The egui memory slot of the queued key presses.
fn keys_id() -> Id {
    Id::unique("codemason_dialog_keys")
}

/// Queue a key press for `App::handle_key`, as if typed: the shell runs the
/// queue after drawing ([`take_keys`]).
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `key` - the TUI key press a dialog control stands for.
pub fn send_key(ctx: &egui::Context, key: KeyInput) {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<KeyInput>>(keys_id())
            .push(key);
    });
    ctx.request_repaint();
}

/// Take the key presses the dialogs queued this frame.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
///
/// # Returns
///
/// The presses in the order they were queued; the queue is left empty.
pub fn take_keys(ctx: &egui::Context) -> Vec<KeyInput> {
    ctx.data_mut(|d| d.remove_temp::<Vec<KeyInput>>(keys_id()))
        .unwrap_or_default()
}

/// A request a dialog makes of app-core that needs the runtime.
///
/// A dialog draws on the UI thread and cannot await, so it queues the request
/// and the shell runs it after drawing, through the App method itself - never
/// as `/<command>` text, so the value (an id, a path) is never re-parsed and
/// never queued behind a running turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogRequest {
    /// Uninstall this connector from the open catalogue.
    UninstallConnector(String),
}

/// The egui memory slot of the queued requests.
fn requests_id() -> Id {
    Id::unique("codemason_dialog_requests")
}

/// Queue a request for the shell to run after drawing ([`take_requests`]).
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `request` - what to run.
pub fn send_request(ctx: &egui::Context, request: DialogRequest) {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<DialogRequest>>(requests_id())
            .push(request);
    });
    ctx.request_repaint();
}

/// Take the requests the dialogs queued this frame.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
///
/// # Returns
///
/// The requests in the order they were queued; the queue is left empty.
pub fn take_requests(ctx: &egui::Context) -> Vec<DialogRequest> {
    ctx.data_mut(|d| d.remove_temp::<Vec<DialogRequest>>(requests_id()))
        .unwrap_or_default()
}

/// A TUI key press of `key` with no modifiers.
pub(crate) const fn plain(key: Key) -> KeyInput {
    KeyInput {
        key,
        mods: Modifiers::NONE,
    }
}

/// The room a dialog's heading, labels, buttons and hint usually take, in
/// points; a scrolling list or preview inside the dialog leaves this much.
pub(crate) const DIALOG_CHROME: f32 = 200.0;

/// The smallest a dialog's scrolling list or preview shrinks to, in points,
/// so a few rows still show in a short window.
const MIN_BODY_HEIGHT: f32 = 72.0;

/// The file that settings are saved in, as a dialog names it.
pub(crate) fn saved_in() -> String {
    Config::config_write_target().map_or_else(
        || "the user-global codemason.json".to_string(),
        |file| format!("the --config file {}", file.display()),
    )
}

/// The height for a scrolling list or preview inside a dialog: `share` of
/// the window, but short enough that `reserved` points of heading, fields
/// and buttons still fit in the window beside it.
///
/// # Arguments
///
/// * `ctx` - the frame's context, whose window height is used.
/// * `share` - the preferred fraction of the window's height (0..=1).
/// * `reserved` - the points the rest of the dialog needs.
///
/// # Returns
///
/// The list's maximum height, never below a few rows.
pub(crate) fn body_height(ctx: &egui::Context, share: f32, reserved: f32) -> f32 {
    let window = ctx.content_rect().height();
    (window * share)
        .min(window - DIALOG_WINDOW_MARGIN - reserved)
        .max(MIN_BODY_HEIGHT)
}

/// Room a Material dialog leaves around it in the window: its own padding
/// on both sides plus a margin, in points.
pub(crate) const DIALOG_WINDOW_MARGIN: f32 = 80.0;

/// Draw a Material dialog titled `title`, `width` points wide: the
/// `surface_container_high` surface with its headline, the title as its
/// accessible label (`Role::Dialog`), and the backdrop.
///
/// Inside, `panel_fill` is the surface's colour, so a Material text field's
/// floating label cuts its border gap in the right colour. As with
/// [`material_modal`], the App's key handling decides when the dialog closes.
pub(crate) fn material_modal<R>(
    ctx: &egui::Context,
    palette: &crate::palette::Palette,
    id: &str,
    title: &str,
    width: f32,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    material_modal_response(ctx, palette, id, title, width, add_contents).inner
}

/// [`material_modal`], returning egui's whole modal response, for a dialog
/// that closes itself (`ModalResponse::should_close`: Esc or a click on
/// the backdrop) rather than through the App's key handling.
pub(crate) fn material_modal_response<R>(
    ctx: &egui::Context,
    palette: &crate::palette::Palette,
    id: &str,
    title: &str,
    width: f32,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::ModalResponse<R> {
    modal_response(ctx, palette, id, title, width, None, add_contents).0
}

/// [`material_modal`] for a dialog a reader can dismiss: the headline carries
/// a close ("X") icon button at its right (see
/// [`crate::material::dialog::dialog_headline_close`]), which is the dialog's
/// only close affordance - it draws no `Close` in its action row.
///
/// # Arguments
///
/// As [`material_modal_response`], and:
///
/// * `close_label` - the close button's accessible name and hover text.
///
/// # Returns
///
/// egui's modal response and whether the close button was clicked this frame.
pub(crate) fn material_modal_closable<R>(
    ctx: &egui::Context,
    palette: &crate::palette::Palette,
    id: &str,
    title: &str,
    width: f32,
    close_label: &str,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> (egui::ModalResponse<R>, bool) {
    modal_response(
        ctx,
        palette,
        id,
        title,
        width,
        Some(close_label),
        add_contents,
    )
}

/// The Material dialog both [`material_modal_response`] and
/// [`material_modal_closable`] draw: `close_label` adds the headline's close
/// button (`None` draws the plain headline).
///
/// The headline stays put: only the body below it scrolls, so a tall dialog's
/// close button is reachable from any scroll position.
///
/// # Returns
///
/// egui's modal response, and whether the close button was clicked (always
/// `false` when there is none).
fn modal_response<R>(
    ctx: &egui::Context,
    palette: &crate::palette::Palette,
    id: &str,
    title: &str,
    width: f32,
    close_label: Option<&str>,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> (egui::ModalResponse<R>, bool) {
    use crate::material::dialog::{dialog_frame, dialog_headline, dialog_headline_close};
    let mut closed = false;
    let modal = egui::Modal::new(window_slot(ctx, Id::unique(id)))
        .frame(dialog_frame(palette))
        .show(ctx, |ui| {
            // In a small window (or at a large zoom) the dialog keeps inside
            // it: narrower than `width` if need be, and its content scrolls
            // so every field and the actions stay reachable.
            let window = ctx.content_rect();
            ui.set_width(width.min((window.width() - DIALOG_WINDOW_MARGIN).max(0.0)));
            // A centred area offers its last frame's size; let the content
            // grow to the window's bound instead, and scroll past it.
            let max_height = (window.height() - DIALOG_WINDOW_MARGIN).max(0.0);
            ui.set_max_height(max_height);
            ui.visuals_mut().panel_fill = crate::palette::rgb(palette.m3.surface_container_high);
            // The dialog is what shows: the scroll area's visible part, not
            // its (possibly taller) content. A scope's response is made
            // before its content, so it stays beneath the dialog's buttons.
            let shown = ui.scope(|ui| {
                // The headline is drawn above the body's scroller rather than
                // inside it, and the body gets the room it leaves. Scrolling a
                // tall dialog - Code Index, the memory viewer - to read its
                // lower rows used to carry the only close button (the X this
                // headline carries) out of view with it, so closing meant
                // scrolling back to the top first.
                let top = ui.cursor().min.y;
                match close_label {
                    Some(label) => {
                        closed = dialog_headline_close(ui, palette, title, label);
                    }
                    None => dialog_headline(ui, palette, title),
                }
                let body_height = (max_height - (ui.cursor().min.y - top)).max(0.0);
                egui::ScrollArea::vertical()
                    .id_salt("material_dialog_body")
                    .max_height(body_height)
                    .show(ui, add_contents)
                    .inner
            });
            shown
                .response
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Dialog, true, title));
            shown.inner
        });
    (modal, closed)
}

/// The headline of a [`material_modal_framed`] dialog.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Headline<'a> {
    /// The title alone.
    Plain,
    /// The title in the middle, and a close button of this name.
    Close(&'a str),
    /// The title at the left edge, and a close button of this name.
    CloseLeft(&'a str),
}

/// A Material dialog laid out as a fixed headline and footer around a body
/// that takes the room between them (R-43).
///
/// The body's ui is bounded to the room the window leaves
/// (`ui.available_height()` is that room, with no floor), so the body sizes
/// its own scroll area to fit - a table to its rows, a form to its fields -
/// and the footer's actions never scroll away. Only a window too short for
/// the body's fixed parts scrolls the body as a whole. The footer's height is measured as it
/// is drawn and kept for the next frame; a frame whose footer changed height
/// is drawn again, so the layout never shows a frame laid out for an estimate.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `palette` - the colours.
/// * `id` - the dialog's id, unique in the window.
/// * `title` - the headline and the dialog's accessible name.
/// * `width` - the dialog's width, in points, kept inside the window.
/// * `headline` - whether the headline has a close button, and where its title is.
/// * `state` - what the body and the footer both edit.
/// * `body` - draws the body.
/// * `footer` - draws the footer, under the body.
///
/// # Returns
///
/// egui's modal response carrying the body's value, and whether the close
/// button was clicked this frame.
#[allow(clippy::too_many_arguments)]
pub(crate) fn material_modal_framed<S, R>(
    ctx: &egui::Context,
    palette: &crate::palette::Palette,
    id: &str,
    title: &str,
    width: f32,
    headline: Headline<'_>,
    state: &mut S,
    body: impl FnOnce(&mut egui::Ui, &mut S) -> R,
    footer: impl FnOnce(&mut egui::Ui, &mut S),
) -> (egui::ModalResponse<R>, bool) {
    use crate::material::dialog::{
        dialog_frame, dialog_headline, dialog_headline_close, dialog_headline_close_left,
    };
    let footer_id = window_slot(ctx, Id::unique(id)).with("footer_height");
    let mut closed = false;
    let modal = egui::Modal::new(window_slot(ctx, Id::unique(id)))
        .frame(dialog_frame(palette))
        .show(ctx, |ui| {
            let window = ctx.content_rect();
            ui.set_width(width.min((window.width() - DIALOG_WINDOW_MARGIN).max(0.0)));
            let max_height = (window.height() - DIALOG_WINDOW_MARGIN).max(0.0);
            ui.set_max_height(max_height);
            ui.visuals_mut().panel_fill = crate::palette::rgb(palette.m3.surface_container_high);
            let shown = ui.scope(|ui| {
                match headline {
                    Headline::Plain => dialog_headline(ui, palette, title),
                    Headline::Close(label) => {
                        closed = dialog_headline_close(ui, palette, title, label);
                    }
                    Headline::CloseLeft(label) => {
                        closed = dialog_headline_close_left(ui, palette, title, label);
                    }
                }
                let footer_height = ctx.data(|d| d.get_temp::<f32>(footer_id).unwrap_or(0.0));
                // No floor: a floor would push the footer's actions out of a
                // short window, and the body scrolls in whatever room is left.
                let room = (ui.available_height() - footer_height).max(0.0);
                // The body sizes itself to `room`; a body whose fixed parts
                // (a search field, a heading row) need more than a very short
                // window leaves scrolls as a whole instead of pushing the
                // footer out of the window.
                let inner = egui::ScrollArea::vertical()
                    .id_salt("framed_body")
                    .max_height(room)
                    .show(ui, |ui| {
                        ui.set_max_height(room);
                        body(ui, state)
                    })
                    .inner;
                let top = ui.cursor().min.y;
                footer(ui, state);
                // The cursor, not the drawn rect: an empty footer measures 0.
                let measured = ui.cursor().min.y - top;
                if (measured - footer_height).abs() > 0.5 {
                    ctx.data_mut(|d| d.insert_temp(footer_id, measured));
                    ctx.request_discard("dialog footer height changed");
                }
                inner
            });
            shown
                .response
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Dialog, true, title));
            shown.inner
        });
    (modal, closed)
}

/// Draw a Material dialog of a fixed `size` that draws its own header: the
/// `surface_container_high` surface, the backdrop, and `title` as its
/// accessible label (`Role::Dialog`), with no headline and no scrolling of
/// its own (the content lays out, and scrolls, its own panes).
///
/// The content area is `size`, kept inside the window less the margin
/// [`material_modal`] leaves. As with [`material_modal`], the App's key handling
/// decides when the dialog closes.
pub(crate) fn material_modal_sized<R>(
    ctx: &egui::Context,
    palette: &crate::palette::Palette,
    id: &str,
    title: &str,
    size: egui::Vec2,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    use crate::material::dialog::dialog_frame;
    egui::Modal::new(window_slot(ctx, Id::unique(id)))
        .frame(dialog_frame(palette))
        .show(ctx, |ui| {
            let window = ctx.content_rect();
            let size = egui::vec2(
                size.x.min((window.width() - DIALOG_WINDOW_MARGIN).max(0.0)),
                size.y
                    .min((window.height() - DIALOG_WINDOW_MARGIN).max(0.0)),
            );
            ui.visuals_mut().panel_fill = crate::palette::rgb(palette.m3.surface_container_high);
            let shown = ui.scope(|ui| {
                ui.set_min_size(size);
                ui.set_max_size(size);
                add_contents(ui)
            });
            shown
                .response
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Dialog, true, title));
            shown.inner
        })
        .inner
}

/// A Material dialog's action row, right-aligned: the first button is the
/// confirming one (filled, rightmost) unless it cancels (Esc), and the rest
/// are text buttons to its left. Each sends its key press when clicked.
///
/// # Arguments
///
/// * `ui` - the dialog's ui.
/// * `palette` - the colours.
/// * `buttons` - the buttons, confirming first, with their keys.
/// * `confirm_enabled` - whether the confirming button can be pressed.
pub(crate) fn material_actions(
    ui: &mut egui::Ui,
    palette: &crate::palette::Palette,
    buttons: &[(&str, KeyInput)],
    confirm_enabled: bool,
) {
    actions(ui, palette, buttons, confirm_enabled, true);
}

/// [`material_actions`] for a question whose answer cannot be taken back: the
/// second click of a double click is no answer, since the first one was for what
/// was there before the question.
///
/// # Arguments
///
/// * `ui` - the dialog's ui.
/// * `palette` - the colours.
/// * `buttons` - the buttons, confirming first, with their keys.
pub(crate) fn question_actions(
    ui: &mut egui::Ui,
    palette: &crate::palette::Palette,
    buttons: &[(&str, KeyInput)],
) {
    let takes_clicks = !is_multiple_click(ui.ctx());
    actions(ui, palette, buttons, true, takes_clicks);
}

/// Draw the row of [`material_actions`], whose clicks count if `takes_clicks`.
fn actions(
    ui: &mut egui::Ui,
    palette: &crate::palette::Palette,
    buttons: &[(&str, KeyInput)],
    confirm_enabled: bool,
    takes_clicks: bool,
) {
    use crate::material::button::{ButtonKind, button};
    crate::material::dialog::dialog_actions(ui, |ui| {
        for (i, (label, key)) in buttons.iter().enumerate() {
            // Cancelling (Esc) is never the emphasised action.
            let (kind, enabled) = if i == 0 && key.key != Key::Esc {
                (ButtonKind::Filled, confirm_enabled)
            } else {
                (ButtonKind::Text, true)
            };
            let pressed = ui
                .add_enabled_ui(enabled, |ui| button(ui, palette, kind, None, label))
                .inner
                .clicked();
            if pressed && takes_clicks {
                send_key(ui.ctx(), *key);
            }
        }
    });
}

/// A right-aligned action row whose buttons each send one or more keys and
/// take their own enabled state.
///
/// [`material_actions`] sends exactly one key per button and can only gate
/// the confirming one; a dialog that has to move app-core's own cursor
/// before acting, or that gates several buttons, draws its row here. The
/// first button is the rightmost.
///
/// # Arguments
///
/// * `ui` - the dialog's ui.
/// * `palette` - the colours.
/// * `buttons` - `(label, kind, keys, enabled)`, rightmost first.
///
/// # Returns
///
/// Each button's response, in the order given, for a caller that adds to a
/// button's accessibility node (e.g. which one is selected).
pub(crate) fn action_row(
    ui: &mut egui::Ui,
    palette: &crate::palette::Palette,
    buttons: &[(&str, crate::material::button::ButtonKind, &[KeyInput], bool)],
) -> Vec<egui::Response> {
    use crate::material::button::button;
    crate::material::dialog::dialog_actions(ui, |ui| {
        buttons
            .iter()
            .map(|(label, kind, keys, enabled)| {
                let response = ui
                    .add_enabled_ui(*enabled, |ui| button(ui, palette, *kind, None, label))
                    .inner;
                if response.clicked() {
                    for key in *keys {
                        send_key(ui.ctx(), *key);
                    }
                }
                response
            })
            .collect()
    })
    .inner
}

/// A dialog's keyboard hint in the Material small type and
/// `on_surface_variant`.
pub(crate) fn material_hint(ui: &mut egui::Ui, palette: &crate::palette::Palette, hint: &str) {
    ui.label(
        egui::RichText::new(hint)
            .size(crate::metrics::text_size::SMALL)
            .color(crate::palette::rgb(palette.m3.on_surface_variant)),
    );
}
