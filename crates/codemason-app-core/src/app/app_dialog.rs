//! The dialogs that exist once in the [`App`], and for which session each is open.
//!
//! All windows share them. Most act on the current session or its folder when they are
//! answered, so such a dialog may only be answered where the session is shown that it
//! was opened for: `Clear this project's memory?` must not clear that of another
//! project. The App notes the session with each open dialog, and
//! [`App::close_dialogs_of_other_sessions`] closes those whose session is not shown any
//! more, as Escape does.
//!
//! The questions of a session are no such dialogs (`dialog_opener.rs`).

use super::App;
use super::state::ProviderSetupStep;
use crate::input::handle_provider_setup_key;
use crate::input_event::{Key, KeyInput, Modifiers};

/// A dialog that exists once in the [`App`].
///
/// The frontend maps them to what it draws with an exhaustive `match`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppDialog {
    /// The quit confirmation (`App::quit_confirm_open`).
    QuitConfirm,
    /// The question about all workflows with unsaved changes, before quitting
    /// (`App::quit_workflows`).
    QuitWorkflows,
    /// The `/config list` save picker (`App::config_save_picker`).
    ConfigSavePicker,
    /// The command palette (`App::palette`).
    Palette,
    /// The theme editor (`App::theme_editor`).
    ThemeEditor,
    /// The `/theme` picker (`App::theme_picker`).
    ThemePicker,
    /// The input history picker (`App::history_picker`).
    HistoryPicker,
    /// The confirmation of a destructive row action (`App::row_action_confirm`).
    RowAction,
    /// The Memory panel's delete confirmation (`App::pending_memory_delete`).
    MemoryDelete,
    /// The router configuration save confirmation (`App::pending_router_save`).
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
    /// The keyboard shortcuts panel (`App::show_shortcuts`).
    Shortcuts,
    /// The model lists of the provider setup flow (`App::provider_setup`).
    ModelPicker,
    /// The Model Router setup of the provider setup flow.
    Router,
    /// The other steps of the provider setup flow.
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
    /// The `/memory clear` confirmation (`App::memory_clear_confirm_open`).
    MemoryClear,
    /// The `/db prune` confirmation (`App::db_prune_confirm_open`).
    DbPrune,
    /// The `/compact prune --all` confirmation (`App::compact_prune_confirm_open`).
    CompactPrune,
    /// The **Merge it** confirmation (`App::merge_it_confirm`).
    MergeItConfirm,
    /// The question of the workflow editor (`App::workflow_question`).
    WorkflowQuestion,
    /// The research viewer (`App::research_view`).
    ResearchView,
    /// The full-memory view (`App::memory_view`).
    MemoryView,
    /// The output of a teammate (`App::output_view`).
    OutputView,
    /// The project properties dialog (`sidebar.properties`).
    Properties,
    /// The `New session` dialog (`sidebar.new_session`).
    NewSession,
    /// The `Rename session` dialog (`sidebar.rename`).
    Rename,
}

/// What the session of a dialog is noted for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Noted {
    /// A dialog of the App. The steps of the provider setup are one, as
    /// [`AppDialog::Provider`]: each leads to the next.
    App(AppDialog),
    /// Whatever the frontend shows that the App does not know.
    Frontend,
}

impl From<AppDialog> for Noted {
    fn from(dialog: AppDialog) -> Self {
        Self::App(match dialog {
            AppDialog::ModelPicker | AppDialog::Router => AppDialog::Provider,
            other => other,
        })
    }
}

/// The session that each open dialog was opened for. `None` is one that is not stored
/// yet, and an empty id one that was left before it was.
#[derive(Debug, Default)]
pub(super) struct DialogSessions(Vec<(Noted, Option<String>)>);

impl DialogSessions {
    fn has(&self, dialog: Noted) -> bool {
        self.0.iter().any(|(noted, _)| *noted == dialog)
    }
}

impl App {
    /// The open dialogs that exist once in the App, in no particular order. The
    /// questions, menus and completions of a session are none, nor is the menu of the
    /// session list.
    ///
    /// # Returns
    ///
    /// Each open one, whichever window shows it.
    pub fn open_dialogs(&self) -> impl Iterator<Item = AppDialog> + use<> {
        let step = self.provider_setup.as_ref().map(|step| match step {
            ProviderSetupStep::SelectModel { .. } | ProviderSetupStep::SelectRouterModel { .. } => {
                AppDialog::ModelPicker
            }
            ProviderSetupStep::SetupRouter { .. } => AppDialog::Router,
            ProviderSetupStep::SelectProvider { .. }
            | ProviderSetupStep::ClearCredentialConfirm { .. }
            | ProviderSetupStep::EnterKey { .. }
            | ProviderSetupStep::DeviceFlowPending { .. }
            | ProviderSetupStep::OfferCodexImport { .. }
            | ProviderSetupStep::SelectAzureResource { .. }
            | ProviderSetupStep::LoadingModels { .. }
            | ProviderSetupStep::SelectThinkingLevel { .. }
            | ProviderSetupStep::Done { .. }
            | ProviderSetupStep::SelectAgent { .. }
            | ProviderSetupStep::SelectConfiguredProvider { .. }
            | ProviderSetupStep::ShowProviderConfig { .. }
            | ProviderSetupStep::ResetProvider { .. }
            | ProviderSetupStep::GitLabSetup { .. }
            | ProviderSetupStep::GitLabValidating { .. } => AppDialog::Provider,
        });
        let dialogs = [
            (AppDialog::QuitConfirm, self.quit_confirm_open),
            (AppDialog::QuitWorkflows, self.quit_workflows().is_some()),
            (
                AppDialog::ConfigSavePicker,
                self.config_save_picker.is_some(),
            ),
            (AppDialog::Palette, self.palette.is_some()),
            (AppDialog::ThemeEditor, self.theme_editor.is_some()),
            (AppDialog::ThemePicker, self.theme_picker.is_some()),
            (AppDialog::HistoryPicker, self.history_picker.is_some()),
            (AppDialog::RowAction, self.row_action_confirm.is_some()),
            (
                AppDialog::MemoryDelete,
                self.pending_memory_delete.is_some(),
            ),
            (AppDialog::RouterSave, self.pending_router_save.is_some()),
            (AppDialog::PluginStore, self.plugin_store.is_some()),
            (AppDialog::ConnectorStore, self.connector_store.is_some()),
            (AppDialog::BackendPanel, self.backend_panel.is_some()),
            (AppDialog::Desk, self.is_desk_open()),
            (AppDialog::Sandboxes, self.sandbox_panel.is_some()),
            (AppDialog::Shortcuts, self.show_shortcuts),
            (AppDialog::McpDiscover, self.mcp_discover.is_some()),
            (AppDialog::McpServers, self.mcp_manager.is_some()),
            (AppDialog::PluginsList, self.plugins_list.is_some()),
            (AppDialog::LoopSetup, self.loop_setup.is_some()),
            (AppDialog::Notice, self.notice_open),
            (AppDialog::MemoryClear, self.memory_clear_confirm_open),
            (AppDialog::DbPrune, self.db_prune_confirm_open),
            (AppDialog::CompactPrune, self.compact_prune_confirm_open),
            (AppDialog::MergeItConfirm, self.merge_it_confirm_open()),
            (
                AppDialog::WorkflowQuestion,
                self.workflow_question().is_some(),
            ),
            (AppDialog::ResearchView, self.research_view.is_some()),
            (AppDialog::MemoryView, self.memory_view.is_some()),
            (AppDialog::OutputView, self.output_view.is_some()),
            (AppDialog::Properties, self.sidebar.properties.is_some()),
            (AppDialog::NewSession, self.sidebar.new_session.is_some()),
            (AppDialog::Rename, self.sidebar.rename.is_some()),
        ];
        let open = dialogs.into_iter().filter(|(_, is_open)| *is_open);
        open.map(|(dialog, _)| dialog).chain(step)
    }

    /// Whether one of [`Self::open_dialogs`] is open.
    ///
    /// # Returns
    ///
    /// `true` while one is, whichever window shows it.
    #[must_use]
    pub fn has_app_dialog(&self) -> bool {
        self.open_dialogs().next().is_some()
    }

    /// How a dialog is closed that is bound to the session it was opened for, without
    /// doing anything: as with Escape. `None` for one that names what it acts on, or
    /// acts on the whole program.
    fn closer_of_bound(&self, dialog: AppDialog) -> Option<fn(&mut Self)> {
        match dialog {
            // It ends with the model of the session, unless it was opened to choose
            // that of the reviews.
            AppDialog::ModelPicker | AppDialog::Router | AppDialog::Provider => {
                (!self.review_model_pick).then_some(Self::close_provider_setup)
            }
            AppDialog::HistoryPicker => Some(|app| app.history_picker = None),
            AppDialog::RouterSave => Some(Self::cancel_pending_router_save),
            // Both mark what is installed for the project of the session, and connectors
            // install into or remove from it. One that runs already goes on, and reports
            // to its session.
            AppDialog::PluginStore => Some(Self::close_plugin_store),
            AppDialog::ConnectorStore => Some(Self::close_connector_catalogue),
            AppDialog::BackendPanel => Some(Self::close_backend_panel),
            AppDialog::McpDiscover => Some(|app| app.mcp_discover = None),
            AppDialog::McpServers => Some(|app| app.mcp_manager = None),
            AppDialog::PluginsList => Some(|app| app.plugins_list = None),
            AppDialog::LoopSetup => Some(|app| super::handle_loop_setup_key(app, ESCAPE)),
            AppDialog::MemoryClear => Some(Self::close_memory_clear_confirm),
            AppDialog::DbPrune => Some(Self::close_db_prune_confirm),
            AppDialog::CompactPrune => Some(Self::close_compact_prune_confirm),
            // Its actions run in the session, with its model.
            AppDialog::ResearchView => Some(|app| app.research_view = None),
            // It looks for the teammate in the session, whose choice of one ends with it
            // (`close_dialogs_of_other_sessions`).
            AppDialog::OutputView => Some(|app| app.output_view = None),
            // The palette holds nothing of a session: what is chosen runs in the one that
            // its window shows then.
            AppDialog::Palette
            | AppDialog::QuitConfirm
            | AppDialog::QuitWorkflows
            | AppDialog::ConfigSavePicker
            | AppDialog::ThemeEditor
            | AppDialog::ThemePicker
            | AppDialog::RowAction
            | AppDialog::MemoryDelete
            | AppDialog::Desk
            | AppDialog::Sandboxes
            | AppDialog::Shortcuts
            | AppDialog::Notice
            | AppDialog::MergeItConfirm
            | AppDialog::WorkflowQuestion
            | AppDialog::MemoryView
            | AppDialog::Properties
            | AppDialog::NewSession
            | AppDialog::Rename => None,
        }
    }

    /// Leave the provider setup, from whichever step: Escape goes back from some.
    fn close_provider_setup(&mut self) {
        // From the models of the router to the router, and out of that.
        for _ in 0..2 {
            if self.provider_setup.is_some() {
                handle_provider_setup_key(self, ESCAPE);
            }
        }
    }

    /// Note the session `id` with every open dialog that has none yet. Call it before
    /// another session becomes the current one.
    pub(super) fn note_dialog_sessions(&mut self, id: Option<&str>) {
        let is_at_rest = !self.is_swapped_in();
        let mut open: Vec<Noted> = self.open_dialogs().map(Noted::from).collect();
        let windows = &mut self.session_windows;
        if windows.has_frontend_dialog {
            open.push(Noted::Frontend);
        }
        let sessions = &mut windows.dialog_sessions;
        sessions.0.retain(|(dialog, _)| open.contains(dialog));
        if is_at_rest {
            // The selected session was stored meanwhile.
            for (_, session) in sessions.0.iter_mut().filter(|(_, it)| it.is_none()) {
                *session = id.map(str::to_string);
            }
        }
        for dialog in open {
            if !sessions.has(dialog) {
                sessions.0.push((dialog, id.map(str::to_string)));
            }
        }
    }

    /// Close the dialogs that are bound to another session than the one shown where
    /// the dialogs are, without doing anything. Call it when no session is entered.
    ///
    /// # Arguments
    ///
    /// * `shown` - the full id of the session shown there; `None` when it is not
    ///   stored yet.
    ///
    /// # Returns
    ///
    /// Whether the dialog of the frontend ([`Self::note_frontend_dialog`]) was opened
    /// for another session. The frontend closes it if it is bound to that.
    pub fn close_dialogs_of_other_sessions(&mut self, shown: Option<&str>) -> bool {
        let selected = self.session.session_id.clone();
        self.note_dialog_sessions(selected.as_deref());
        let mut others = Vec::new();
        let mut output_session = None;
        for (dialog, session) in &mut self.session_windows.dialog_sessions.0 {
            if session.as_deref() != shown {
                others.push(*dialog);
                if *dialog == Noted::App(AppDialog::OutputView) {
                    output_session.clone_from(session);
                }
                // One that stays open is no longer that session's.
                *session = shown.map(str::to_string);
            }
        }
        if others.is_empty() {
            return false;
        }
        for dialog in self.open_dialogs() {
            if others.contains(&dialog.into())
                && let Some(close) = self.closer_of_bound(dialog)
            {
                close(self);
            }
        }
        if let Some(view) = output_session.and_then(|id| self.open_view_mut(&id)) {
            view.selected_agent_session_id = None;
        }
        others.contains(&Noted::Frontend)
    }

    /// Tell the App whether the frontend shows a dialog of its own, which the App
    /// does not know. Call it before [`Self::housekeeping`].
    ///
    /// # Arguments
    ///
    /// * `is_open` - whether one is open.
    /// * `shown` - the full id of the session shown where it is, for which it was
    ///   opened if it is new.
    pub fn note_frontend_dialog(&mut self, is_open: bool, shown: Option<&str>) {
        let windows = &mut self.session_windows;
        windows.has_frontend_dialog = is_open;
        let sessions = &mut windows.dialog_sessions;
        if !is_open {
            sessions.0.retain(|(dialog, _)| *dialog != Noted::Frontend);
        } else if !sessions.has(Noted::Frontend) {
            sessions
                .0
                .push((Noted::Frontend, shown.map(str::to_string)));
        }
    }
}

/// The key that closes a dialog without doing anything.
const ESCAPE: KeyInput = KeyInput {
    key: Key::Esc,
    mods: Modifiers::NONE,
};
