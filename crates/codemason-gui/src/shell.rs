//! The eframe application that draws the codemason window.
//!
//! The shell renders the dock ([`crate::dock`], craft-ui's `DockArea`)
//! above the status bar ([`status_bar_ui`]), and over them the App's active
//! modal dialog ([`dialogs::show`]). Each dock pane maps to its panel: the
//! message transcript ([`MessagesView`]), whose research progress messages are
//! drawn as their cards in place
//! ([`crate::panels::research_widget`]), the input queue ([`queue_ui`])
//! above the prompt editor ([`prompt_ui`]), which edits the App's own input
//! buffer, the sessions sidebar ([`SessionsView`]), the log panel
//! ([`crate::panels::log::log_ui`]), the task list
//! ([`crate::panels::tasks::tasks_ui`]), the memories
//! ([`crate::panels::memory::memory_ui`]), the context-window
//! breakdown ([`crate::panels::context::context_ui`]) and the Agents and Teams window tables
//! (`agents_ui`, `teams_ui`). The queue pane, whose list
//! is drawn above the prompt, draws a labelled placeholder.
//!
//! # Dock visibility and persistence
//!
//! The App's panel flags are the single source of truth for which panes
//! are shown. Before drawing, each frame runs [`dock::sync_visibility`]
//! with [`dock::pane_wanted`], so `Alt+L`, `Alt+S` and every other path
//! that flips a flag (slash commands, app-core's own rules such as "the log
//! dismisses the other side panels") shows or hides the matching pane in
//! the same frame. A pane closed from the dock's chrome is hidden through
//! app-core ([`dock::close_in_app`]: app-core's own hide action, or the
//! pane's toggle chord sent through `App::handle_key` as the shortcut is)
//! instead of changing the layout, and the next sync hides it. A pane
//! app-core starts sending the keyboard to ([`dock::pane_takes_keys`]) is
//! brought to the front of its tab group, and the sessions sidebar is kept
//! in front for as long as it has the keyboard, so keys never go to a
//! covered pane. A pane toggled on in the focused sidebar's tab group
//! (`Alt+I`, `Alt+M`) takes the front instead, and the sidebar gives up the
//! keyboard (`sessions_sidebar_state::unfocus`, as a press outside it).
//! The other actions the dock returns (moves, resizes, tab switches,
//! floats) are applied to the layout. A pane that has a window of its own
//! ([`crate::panel_windows`]) is out of the layout until that is closed, and is
//! drawn there (the private module `panel_windows`). A session can have one too,
//! with its transcript and prompt (`session_windows`), and so can what the Workflow tab
//! shows, which leaves an empty tab (`workflow_windows`).
//! With a layout file
//! ([`Shell::with_layout_file`]) the layout and the hidden panes' places
//! are loaded at start ([`dock::load_dock`]), and every
//! change is saved once no pointer button is held (so a drag is saved once,
//! when it ends) and when the window is asked to close.
//! [`Shell::logic`], which eframe also runs while the window is hidden,
//! drains the agent-event queue and the tracing log channel into the `App`
//! and runs app-core's background housekeeping pass (`App::housekeeping`)
//! and the App's timers (`App::poll_timers`). Each shown frame then
//! prepares the prompt's input
//! ([`PromptInput::prepare`]) and the active dialog's ([`dialogs::prepare`]),
//! then routes the frame's key presses to `App::handle_key` through
//! [`KeyRouter`] before any widget reads them. After drawing it runs the key
//! presses the dialogs' buttons sent ([`dialogs::take_keys`]).
//!
//! [`queue_ui`]: crate::panels::queue::queue_ui
//! [`prompt_ui`]: crate::panels::prompt::prompt_ui

mod actions;
mod background;
mod dialog_home;
mod dock_sync;
mod dock_view;
mod file_answers;
mod input;
mod main_requests;
mod overlays;
mod panel_windows;
mod reveal;
mod session_windows;
mod shared;
mod tab_menu;
mod windows;
mod workflow_windows;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use codemason_agent::event::Event;
use codemason_app_core::app::{App, UiCommand, WorkflowId};
use codemason_app_core::input_event::KeyInput;
use codemason_app_core::log_channel::TuiLogReceiver;
use codemason_app_core::sessions_sidebar_state;
use craft_ui::docking::{Action, Layout, Location};
use tokio::runtime::Handle;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::dialogs::{self, Front};
use crate::dock::{self, HiddenPanes, PaneId};
use crate::keys::{KeyRouter, default_keymap};
use crate::palette::Palette;
use crate::panel_windows::{PanelWindows, WindowKey};
use crate::panels::messages::MessagesView;
use crate::panels::prompt::PromptInput;
use crate::panels::sessions::SessionsView;
use crate::panels::status_bar::status_bar_ui;
use crate::panels::workflow_tab;
use crate::platform::clipboard;
use crate::platform::files::FileDialogs;
use crate::platform::menu::{self, MenuAction};
use crate::platform::window::WindowGeometry;
use crate::ribbon::{RibbonState, ribbon_ui, title_strip_ui};
use crate::theme::ThemeApplier;
pub use background::wake_after;
use dock_view::tab_click_keys;
use file_answers::FileAnswer;
use main_requests::MainCall;
use session_windows::SessionWindow;
pub use shared::SharedShell;
use windows::{ClosedWindow, waiting_note};
use workflow_windows::WorkflowCall;

pub use crate::panels::prompt::PROMPT_LABEL;

/// Event and log sources a running window drains each frame.
struct Sources {
    events: UnboundedReceiver<Event>,
    logs: TuiLogReceiver,
    runtime: Handle,
}

/// The codemason window: an [`eframe::App`] over the frontend-neutral
/// [`App`].
pub struct Shell {
    app: App,
    prompt: PromptInput,
    /// What was typed in the same frame as a key of the tabs and waits for the
    /// next one, see [`Self::split_at_tab_key`].
    waiting_for_tab: Vec<egui::Event>,
    /// Whether a dialog was in front when the last frame ended.
    had_dialog: bool,
    /// The permission request whose card was last brought to the front.
    followed_permission: Option<String>,
    sources: Option<Sources>,
    keys: KeyRouter,
    messages: MessagesView,
    sessions: SessionsView,
    /// The dock layout drawn each frame.
    layout: Layout<PaneId>,
    /// Where each hidden pane was, so showing it again puts it back.
    hidden: HiddenPanes,
    /// The file the layout is loaded from and saved to, if any.
    layout_file: Option<PathBuf>,
    /// Whether the layout changed since it was last saved.
    layout_dirty: bool,
    /// The panes app-core sent the keyboard to last frame.
    key_panes: BTreeSet<PaneId>,
    /// `dock::shown_left_tab` as last synced with the left column's front
    /// tab, so a panel app-core turned on (`Alt+L`, `/log`, ...) is told from
    /// a tab the user picked.
    left_tab_shown: Option<PaneId>,
    /// The pane whose window, if it was moved to one, comes to the front of the
    /// others when the dock is drawn next.
    raised: Option<PaneId>,
    /// The panes, sessions and workflows that have a window of their own.
    windows: PanelWindows,
    /// What the windows of the sessions have beside the App, by session id.
    session_windows: BTreeMap<String, SessionWindow>,
    /// The tab of the left column whose window was closed, until its panel is
    /// turned on.
    came_back: Option<PaneId>,
    /// Where the floating panes were docked before, to go back there.
    docked_places: BTreeMap<PaneId, Location<PaneId>>,
    /// Whether the session list had the keyboard when that was last looked at.
    list_had_keys: bool,
    /// What to do about the keyboards of the workflows' windows, each when it is drawn
    /// next.
    workflow_calls: BTreeMap<WorkflowId, WorkflowCall>,
    /// The workflows that were open when that was looked at last, the one of the main
    /// tab included.
    known_workflows: Vec<WorkflowId>,
    /// The workflows whose windows could not call for a person because a dialog stopped
    /// them. Those that still ask something do it when it is closed.
    uncalled_workflows: BTreeSet<WorkflowId>,
    /// The same as `workflow_calls` for the keyboard of the main window.
    main_call: Option<fn(&egui::Context, &mut App)>,
    /// The actions without a key press that were asked for in a panel window.
    /// They run in the next frame of the main one.
    window_actions: Vec<String>,
    /// The panel windows that were closed, until the same time.
    closed_windows: Vec<ClosedWindow>,
    /// What was shown in the windows that go away in this frame of the main one.
    removed_windows: Vec<WindowKey>,
    /// Whether [`Self::logic`] has run since the last frame of the main window. In
    /// the pass of a panel window that means that the desktop does not draw it.
    awaits_frame: bool,
    /// How the other windows have called for the main one since then.
    main_call_state: MainCall,
    /// Whether the main window does now what a queue has asked it for.
    runs_queued: bool,
    /// Whether the next frame of the main window forgets the keys and the clicks
    /// that come with it: another session was selected meanwhile, or a question has
    /// come up.
    drops_input: bool,
    /// Whether a dialog stopped the panel windows at the end of the last frame.
    blocked_windows: bool,
    /// The window that shows the dialog that is open, or `None` for the main one.
    dialog_home: Option<WindowKey>,
    /// What the main window has shown in front in its last frame.
    drawn_front: Option<Front>,
    /// Whether an overlay was open when the App was told last.
    had_overlay: bool,
    /// Whether the main window waited for the dialog of another one in its last
    /// frame.
    had_to_wait: bool,
    /// Puts the floating pane window that is being dragged back where it was.
    window_drag: Option<Action<PaneId>>,
    /// Toggle chords that close panes closed from the dock's chrome, run
    /// through `App::handle_key` after drawing.
    close_keys: Vec<KeyInput>,
    /// Toggle chords that bring the App's panel flags in line with a tab
    /// picked in the left column, run through `App::handle_key` after
    /// drawing.
    left_tab_keys: Vec<Vec<KeyInput>>,
    /// Installs the visuals of the App's theme, again when it changes.
    theme: ThemeApplier,
    /// The native file dialogs the ribbon queues.
    files: FileDialogs,
    /// What was chosen in them, until its session can take it.
    file_answers: Vec<FileAnswer>,
    /// app-core's exit steps have run (once, whichever path quit).
    quit_finished: bool,
    /// Arm app-core's exit safety net when quitting (the real window only;
    /// a test process must not be ended by it).
    force_exit: bool,
    /// The longest the exit steps wait for the MCP servers to stop.
    quit_mcp_timeout: std::time::Duration,
    /// The native menu bar (macOS) and the layout it shows.
    native_menu: Option<(craft_menu::NativeMenu, craft_menu::Layout)>,
    /// The saved window geometry, kept up to date while the window runs.
    geometry: Option<WindowGeometry>,
    /// Set by the Ctrl+C / SIGTERM task ([`crate::signal`]): quit.
    shutdown_signal: Option<Arc<AtomicBool>>,
    /// The ribbon's open tab and collapsed state.
    ribbon: RibbonState,
    /// Where the ribbon's collapsed state is saved, when it is.
    ribbon_file: Option<PathBuf>,
    /// When (egui time) each pane was last shown, while it fades in.
    opened: BTreeMap<PaneId, f64>,
    /// Who draws the window frame ([`crate::title_bar`]); the system unless
    /// [`Shell::with_title_bar`] says otherwise.
    frame: craft_window::policy::Frame,
    /// The `movable` flag last given to the macOS window.
    #[cfg(target_os = "macos")]
    movable_applied: Option<bool>,
    /// `/editor`: the prompt out in an external editor.
    external_edit: crate::external_edit::ExternalEdit,
    /// The Cleanup dialog chose Delete on this frame. The pass starts, but its
    /// progress modal waits one frame so it never shares a frame with the dialog
    /// it replaced.
    cleanup_started: bool,
}

impl std::fmt::Debug for Shell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shell")
            .field("input", &self.app.session.input)
            .field("has_sources", &self.sources.is_some())
            .finish_non_exhaustive()
    }
}

impl Shell {
    /// Create a shell over `app` with no event or log sources attached.
    ///
    /// # Arguments
    ///
    /// * `app` - the application state to render.
    ///
    /// # Returns
    ///
    /// A shell over the App's prompt and the default keymap of the platform
    /// this build runs on.
    #[must_use]
    pub fn new(mut app: App) -> Self {
        // The GUI draws the keyboard shortcuts panel
        // (`dialogs::shortcuts`), so `?` on an empty prompt opens it, as in
        // the TUI.
        app.shortcuts_panel_enabled = true;
        Self {
            app,
            prompt: PromptInput::default(),
            waiting_for_tab: Vec::new(),
            had_dialog: false,
            followed_permission: None,
            sources: None,
            keys: KeyRouter::new(default_keymap(craft_keymap::Platform::current())),
            messages: MessagesView::default(),
            sessions: SessionsView::default(),
            layout: dock::default_layout(),
            hidden: HiddenPanes::new(),
            layout_file: None,
            layout_dirty: false,
            key_panes: BTreeSet::new(),
            left_tab_shown: None,
            raised: None,
            windows: PanelWindows::default(),
            session_windows: BTreeMap::new(),
            came_back: None,
            docked_places: BTreeMap::new(),
            list_had_keys: false,
            workflow_calls: BTreeMap::new(),
            uncalled_workflows: BTreeSet::new(),
            known_workflows: Vec::new(),
            main_call: None,
            window_actions: Vec::new(),
            closed_windows: Vec::new(),
            removed_windows: Vec::new(),
            awaits_frame: false,
            main_call_state: MainCall::None,
            runs_queued: false,
            drops_input: false,
            blocked_windows: false,
            dialog_home: None,
            drawn_front: None,
            had_overlay: false,
            had_to_wait: false,
            window_drag: None,
            close_keys: Vec::new(),
            left_tab_keys: Vec::new(),
            theme: ThemeApplier::default(),
            files: FileDialogs::new(),
            file_answers: Vec::new(),
            quit_finished: false,
            force_exit: false,
            quit_mcp_timeout: codemason_app_core::app::quit::MCP_SHUTDOWN_TIMEOUT,
            native_menu: None,
            geometry: None,
            shutdown_signal: None,
            ribbon: RibbonState::default(),
            ribbon_file: None,
            opened: BTreeMap::new(),
            frame: craft_window::policy::Frame::Native,
            #[cfg(target_os = "macos")]
            movable_applied: None,
            external_edit: crate::external_edit::ExternalEdit::default(),
            cleanup_started: false,
        }
    }

    /// Draw the window frame as `frame` says: with an app-drawn frame the
    /// title strip is the window's title bar on every theme, with caption
    /// buttons where the desktop puts them, and the window edges resize it.
    ///
    /// # Arguments
    ///
    /// * `frame` - the frame the window was opened with
    ///   ([`crate::title_bar::decide_frame`]).
    ///
    /// # Returns
    ///
    /// The shell drawing that frame.
    #[must_use]
    pub fn with_title_bar(mut self, frame: craft_window::policy::Frame) -> Self {
        self.frame = frame;
        self
    }

    /// Load the dock layout from `path` and save it back there when it
    /// changes ([`dock::load_layout`], [`dock::save_layout`]).
    ///
    /// # Arguments
    ///
    /// * `path` - the JSON layout file, e.g. [`dock::layout_path`]; a
    ///   missing or invalid file starts from [`dock::default_layout`].
    ///
    /// # Returns
    ///
    /// The shell drawing the stored layout.
    #[must_use]
    pub fn with_layout_file(mut self, path: PathBuf) -> Self {
        (self.layout, self.hidden) = dock::load_dock(&path);
        self.layout_file = Some(path);
        self
    }

    /// Load the ribbon's collapsed state from `path` and save it there
    /// whenever it changes ([`crate::ribbon::load_ribbon`],
    /// [`crate::ribbon::save_ribbon`]).
    ///
    /// # Arguments
    ///
    /// * `path` - the JSON state file, e.g. [`crate::ribbon::ribbon_path`].
    ///
    /// # Returns
    ///
    /// The shell with the saved ribbon state.
    #[must_use]
    pub fn with_ribbon_file(mut self, path: PathBuf) -> Self {
        self.ribbon = crate::ribbon::load_ribbon(&path);
        self.ribbon_file = Some(path);
        self
    }

    /// The panes still fading in after being shown.
    #[doc(hidden)]
    #[must_use]
    pub fn fading_panes(&self) -> Vec<PaneId> {
        self.opened.keys().copied().collect()
    }

    /// The dock layout as last drawn.
    ///
    /// # Returns
    ///
    /// The layout, after this frame's visibility sync and dock actions.
    #[doc(hidden)]
    #[must_use]
    pub fn layout(&self) -> &Layout<PaneId> {
        &self.layout
    }

    /// Run `/editor` with `editor`, writing the prompt file in
    /// `scratch_dir`, instead of `$VISUAL` / `$EDITOR` and the system temp
    /// directory.
    ///
    /// # Returns
    ///
    /// The shell using that editor.
    #[must_use]
    pub fn with_external_editor(mut self, editor: String, scratch_dir: PathBuf) -> Self {
        self.external_edit = crate::external_edit::ExternalEdit::with_editor(editor, scratch_dir);
        self
    }

    /// Replace the keyboard shortcuts.
    ///
    /// # Arguments
    ///
    /// * `keymap` - the bindings to use, e.g. from [`crate::keys::load_keymap`].
    ///
    /// # Returns
    ///
    /// The shell routing keys through `keymap`.
    #[must_use]
    pub fn with_keymap(mut self, keymap: craft_keymap::Keymap) -> Self {
        self.keys = KeyRouter::new(keymap);
        self
    }

    /// Add the user's `"<leader> x"` bindings (from
    /// [`crate::keys::load_leader_bindings`]); call after [`Self::with_keymap`].
    #[must_use]
    pub fn with_leader_bindings(
        mut self,
        bindings: std::collections::BTreeMap<char, String>,
    ) -> Self {
        self.keys.bind_after_leader(bindings);
        self
    }

    /// Keep `geometry` (the window placement eframe opened the window with)
    /// up to date: each frame records the window's state, a change is written
    /// once it holds, and the exit steps write it.
    ///
    /// # Arguments
    ///
    /// * `geometry` - the saved window geometry.
    ///
    /// # Returns
    ///
    /// The shell tracking the window's geometry.
    #[must_use]
    pub fn with_window_geometry(mut self, geometry: WindowGeometry) -> Self {
        self.geometry = Some(geometry);
        self
    }

    /// Drive `native` (the macOS menu bar from `menu::install`) each
    /// frame: its clicks run their App action, its key equivalents reach the
    /// key router as key presses, and its built-in Quit takes the close path.
    ///
    /// # Arguments
    ///
    /// * `native` - the installed menu's driver.
    /// * `keymap` - the keymap its items show the shortcuts of.
    ///
    /// # Returns
    ///
    /// The shell driving the menu.
    #[must_use]
    pub fn with_native_menu(
        mut self,
        native: craft_menu::NativeMenu,
        keymap: &craft_keymap::Keymap,
    ) -> Self {
        self.native_menu = Some((native, menu::mac_menu_layout(keymap)));
        self
    }

    /// Arm app-core's exit safety net ([`quit::arm_force_exit`]) when the
    /// window quits, as the terminal frontend does: the process ends
    /// [`quit::FORCE_EXIT_AFTER`] after the session is saved if teardown has
    /// not finished. For the real window only.
    ///
    /// [`quit::arm_force_exit`]: codemason_app_core::app::quit::arm_force_exit
    /// [`quit::FORCE_EXIT_AFTER`]: codemason_app_core::app::quit::FORCE_EXIT_AFTER
    ///
    /// # Returns
    ///
    /// The shell arming the net on quit.
    #[must_use]
    pub fn with_force_exit(mut self) -> Self {
        self.force_exit = true;
        self
    }

    /// Quit through the normal quit path once `flag` is set: the flag
    /// [`crate::signal::spawn_shutdown_signal_task`] sets on Ctrl+C or
    /// SIGTERM. [`Self::logic`] checks it each pass.
    ///
    /// # Arguments
    ///
    /// * `flag` - the shutdown flag.
    ///
    /// # Returns
    ///
    /// The shell watching the flag.
    #[must_use]
    pub fn with_shutdown_signal(mut self, flag: Arc<AtomicBool>) -> Self {
        self.shutdown_signal = Some(flag);
        self
    }

    /// Wait at most `timeout` for the MCP servers to stop when quitting
    /// (default [`MCP_SHUTDOWN_TIMEOUT`]; tests pass a short bound).
    ///
    /// [`MCP_SHUTDOWN_TIMEOUT`]: codemason_app_core::app::quit::MCP_SHUTDOWN_TIMEOUT
    ///
    /// # Arguments
    ///
    /// * `timeout` - the longest wait for the MCP shutdown.
    #[doc(hidden)]
    pub fn set_quit_mcp_timeout(&mut self, timeout: std::time::Duration) {
        self.quit_mcp_timeout = timeout;
    }

    /// Before egui reads the frame's input: add the native menu's key
    /// equivalents as the key presses they were (eframe's
    /// `raw_input_hook`). Nothing without a native menu.
    ///
    /// # Arguments
    ///
    /// * `raw` - the frame's raw input.
    pub fn native_menu_input(&mut self, raw: &mut egui::RawInput) {
        if let Some((native, _)) = self.native_menu.as_mut() {
            native.raw_input(raw);
        }
    }

    /// Run the native menu's clicks and keep it in step: while a dialog
    /// holds the keyboard only the built-in items run (Quit still asks the
    /// window to close). So it is under the menu of a fixed tab. Without
    /// attached sources the clicks are dropped.
    fn run_native_menu(&mut self, ctx: &egui::Context) {
        let modal = dialogs::locks_prompt(&self.app)
            || dialogs::overlay_open(ctx)
            || self.waits_for_dialog(ctx, None)
            || crate::dock_tabs::open_menu(ctx).is_some();
        let Some((native, layout)) = self.native_menu.as_mut() else {
            return;
        };
        native.set_gate(craft_menu::Gate {
            modal,
            text_editing: ctx.egui_wants_keyboard_input(),
            ..craft_menu::Gate::default()
        });
        let clicks = native.take_clicks(ctx);
        let clashes = native.sync_with(0, || layout.clone());
        if !clashes.is_empty() {
            tracing::debug!(?clashes, "native menu shortcut clashes");
        }
        let Some(sources) = self.sources.as_ref() else {
            return;
        };
        for command in clicks {
            match menu::menu_action(&command) {
                Some(MenuAction::Key(key)) => {
                    // A chosen command: its Esc is the Stop command.
                    self.app.esc_stops_turn = true;
                    sources.runtime.block_on(self.app.handle_key(key));
                }
                Some(MenuAction::Command(command)) => {
                    sources.runtime.block_on(self.app.run_ui_command(command));
                }
                Some(MenuAction::About) => dialogs::about::open(ctx),
                Some(MenuAction::CodeIndex) => dialogs::code_index::open(ctx),
                Some(MenuAction::Swarm) => dialogs::swarm::open(ctx),
                Some(MenuAction::Cleanup) => dialogs::cleanup::open(ctx, &self.app),
                Some(MenuAction::Scheduled) => dialogs::scheduled::open(ctx, &self.app),
                Some(MenuAction::Websearch) => {
                    dialogs::websearch::open_for_app(ctx, &self.app);
                }
                Some(MenuAction::Dirs) => {
                    dialogs::dirs::open_for_app(ctx, &self.app);
                }
                Some(MenuAction::WebsearchTest) => {
                    dialogs::websearch_test::open(ctx, Some(&sources.runtime));
                }
                Some(MenuAction::Reviews) => {
                    dialogs::reviews::open_for_app(ctx, &self.app);
                }
                Some(MenuAction::SpecCreate) => dialogs::spec_create::open(ctx),
                Some(MenuAction::SpecList) => {
                    sources.runtime.block_on(self.app.spec_list_from_menu());
                }
                Some(MenuAction::SpecImplement) => {
                    let specs_root = self.app.cwd_path.join("specs");
                    dialogs::spec_implement::open(ctx, &specs_root);
                }
                Some(MenuAction::ResearchCreate) => {
                    dialogs::research_create::open(ctx, self.app.research_create_context());
                }
                Some(MenuAction::ResearchList) => {
                    dialogs::research_list::open(ctx, &mut self.app);
                }
                Some(MenuAction::ResearchCancel) => {
                    self.app.cancel_latest_research_run();
                }
                None => tracing::debug!(?command, "menu command without an action"),
            }
            ctx.request_repaint();
        }
    }

    /// Attach the queues the shell drains each frame.
    ///
    /// # Arguments
    ///
    /// * `events` - agent events from [`crate::bridge::spawn_event_bridge`].
    /// * `logs` - tracing records for the log panel.
    /// * `runtime` - the tokio runtime that drives `App::handle_event`.
    ///
    /// # Returns
    ///
    /// The shell with its sources attached.
    #[must_use]
    pub fn with_sources(
        mut self,
        events: UnboundedReceiver<Event>,
        logs: TuiLogReceiver,
        runtime: Handle,
    ) -> Self {
        self.sources = Some(Sources {
            events,
            logs,
            runtime,
        });
        self
    }

    /// Draw the window contents into `ui`.
    ///
    /// # Arguments
    ///
    /// * `ui` - the root ui of the window.
    pub fn show(&mut self, ui: &mut egui::Ui) {
        // Panels and dialogs call App methods directly (a sidebar click
        // opens a session, which spawns): enter the runtime here too, so a
        // caller other than `draw_frame` cannot reach them outside it.
        let runtime = self.runtime();
        let _context = runtime.as_ref().map(Handle::enter);
        // A changed theme restyles the window (a repaint is requested,
        // so the next pass draws with the new visuals).
        let tokens = crate::theme::active_tokens(&self.app, ui.ctx());
        self.theme.sync(ui.ctx(), &tokens);
        self.sync_dock(ui.ctx());
        let palette = Palette::from_tokens(&tokens);
        let is_waiting = self.waits_for_dialog(ui.ctx(), None);
        let menus_enabled = !is_waiting && !dialogs::locks_prompt(&self.app);
        let mut chosen = None;
        let title = self.window_title();
        let frame = &self.frame;
        egui::Panel::top("title_strip").show(ui, |ui| {
            // The caption buttons stay usable while a modal asks.
            chosen = title_strip_ui(ui, &palette, &title, menus_enabled, frame);
        });
        let area = ui.available_rect_before_wrap();
        if is_waiting {
            ui.disable();
        }
        let was_collapsed = self.ribbon.collapsed;
        egui::Panel::top("ribbon").show(ui, |ui| {
            ui.add_enabled_ui(menus_enabled, |ui| {
                chosen = ribbon_ui(ui, &palette, &mut self.ribbon, &self.app).or(chosen);
            });
        });
        dialogs::banner::set_content_top(ui.ctx(), ui.available_rect_before_wrap().top());
        if self.ribbon.collapsed != was_collapsed
            && let Some(path) = &self.ribbon_file
            && let Err(err) = crate::ribbon::save_ribbon(path, &self.ribbon)
        {
            tracing::warn!(%err, "ribbon state not saved");
        }
        if let Some(action) = chosen {
            self.run_ribbon_action(ui.ctx(), action);
        }
        let mut service_command: Option<UiCommand> = None;
        egui::Panel::bottom("status_bar").show(ui, |ui| {
            // The interface controls take their places at the right first,
            // so the summary wraps in the width left over instead of running
            // under them. Right to left: the interface scale, then the YOLO
            // toggle, so YOLO sits to its left.
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    crate::panels::status_bar::zoom_ui(ui, &palette);
                    crate::panels::status_bar::yolo_toggle_ui(ui, &mut self.app, &palette);
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        service_command = status_bar_ui(ui, &mut self.app, &palette);
                    });
                });
            });
        });
        if let Some(command) = service_command {
            self.run_service_command(ui.ctx(), command);
        }
        // Also while the run is hidden, and before a click on it counts.
        crate::panels::workflow::follow_pointer(ui.ctx());
        let mut sessions_rect = None;
        egui::CentralPanel::default().show(ui, |ui| {
            sessions_rect = self.show_dock(ui, &palette);
            self.follow_reveal_request(ui.ctx());
            self.windows.follow_raised(ui.ctx());
            self.show_tab_menu(ui.ctx(), &palette);
        });
        workflow_tab::keyboard::hold(ui, &self.app);
        self.drawn_front = self.front_of_main(ui.ctx());
        if is_waiting {
            let text = self.waiting_text(ui.ctx());
            if waiting_note(ui.ctx(), area, &palette, &text) {
                self.raise_dialog_home(ui.ctx());
            }
        } else {
            self.show_dialogs(ui.ctx(), &palette);
        }
        if matches!(self.frame, craft_window::policy::Frame::Integrated(_)) {
            crate::title_bar::resize_edges(ui.ctx());
        }
        #[cfg(target_os = "macos")]
        if matches!(self.frame, craft_window::policy::Frame::Inset(_)) {
            craft_window::title_bar::sync_movable(ui.ctx(), &mut self.movable_applied);
        }
        self.unfocus_sidebar_on_press_outside(ui.ctx(), sessions_rect);
        if !is_waiting {
            self.run_close_keys(ui.ctx());
        }
        self.save_layout_when_due(ui.ctx());
    }

    /// Send the toggle chords of panes closed from the dock's chrome
    /// through `App::handle_key`, as the keyboard shortcut does. Without
    /// attached sources there is no runtime, so they are dropped.
    fn run_close_keys(&mut self, ctx: &egui::Context) {
        // A dialog in front would take the keys of the tab that came back.
        if self.came_back.is_some() && !dialogs::is_in_front(ctx, &self.app) {
            self.came_back = None;
            self.left_tab_keys
                .push(tab_click_keys(&self.layout, &self.app));
        }
        let keys = std::mem::take(&mut self.close_keys);
        // A tab pick's keys are ordered: the panels they turn off come before
        // the one they turn on, and each pick's batch runs in order.
        let batches = std::mem::take(&mut self.left_tab_keys);
        let Some(sources) = self.sources.as_ref() else {
            return;
        };
        if keys.is_empty() && batches.is_empty() {
            return;
        }
        for key in keys {
            sources.runtime.block_on(self.app.handle_key(key));
        }
        for keys in batches {
            for key in keys {
                sources.runtime.block_on(self.app.handle_key(key));
            }
        }
        ctx.request_repaint();
    }

    /// The title strip's text: the app name and the project folder.
    /// The title strip's text: the focused session's title (as the
    /// sidebar lists it), else the project folder, after the app name.
    fn window_title(&mut self) -> String {
        sessions_sidebar_state::refresh_if_dirty(&mut self.app);
        let subject = sessions_sidebar_state::current_title(&mut self.app).or_else(|| {
            self.app
                .cwd_path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        });
        match subject {
            Some(subject) => format!("codemason - {subject}"),
            None => "codemason".to_string(),
        }
    }

    /// A press anywhere outside the sessions sidebar takes the keyboard
    /// from it, as a click outside it does in the TUI.
    fn unfocus_sidebar_on_press_outside(
        &mut self,
        ctx: &egui::Context,
        sessions_rect: Option<egui::Rect>,
    ) {
        if !self.app.sidebar.focused {
            return;
        }
        let press = ctx.input(|i| {
            i.pointer
                .any_pressed()
                .then(|| i.pointer.press_origin())
                .flatten()
        });
        if let Some(at) = press
            && !sessions_rect.is_some_and(|rect| rect.contains(at))
            && ctx.memory(|m| m.top_modal_layer().is_none())
        {
            sessions_sidebar_state::unfocus(&mut self.app);
        }
    }

    /// Run one whole frame: [`Self::logic`], then route the keys and draw,
    /// then show a file dialog the frame queued (with no parent window).
    ///
    /// eframe calls the two halves separately (`eframe::App::logic` and
    /// `eframe::App::ui`); harnesses that drive only a `Ui` call this.
    ///
    /// # Arguments
    ///
    /// * `ui` - the root ui of the window.
    pub fn update(&mut self, ui: &mut egui::Ui) {
        let runtime = self.runtime();
        let _context = runtime.as_ref().map(Handle::enter);
        self.logic(ui.ctx());
        self.draw_frame(ui);
        self.files.show_pending(None);
    }

    /// Route this frame's keys and draw it (the shown half of a frame).
    fn draw_frame(&mut self, ui: &mut egui::Ui) {
        // Panels and dialogs call App methods directly (a sidebar click
        // opens a session); they run inside the runtime context too.
        let runtime = self.runtime();
        let _context = runtime.as_ref().map(Handle::enter);
        crate::label_selection::install(ui.ctx());
        crate::text_cursor::install(ui.ctx());
        self.awaits_frame = false;
        self.main_call_state = MainCall::None;
        self.settle_workflows(ui.ctx());
        self.settle_dialog_home(ui.ctx());
        let was_waiting = std::mem::take(&mut self.had_to_wait);
        let front = self.front_of_main(ui.ctx());
        // Before anything reads it.
        if std::mem::take(&mut self.drops_input) || (was_waiting && front.is_some()) {
            self.drop_frame_input(ui.ctx());
        }
        self.follow_panel_windows(ui.ctx());
        self.settle_dialog_home(ui.ctx());
        let new_front = self.front_of_main(ui.ctx());
        if new_front.is_some() && new_front != front {
            // A window that has just closed has left its question here, or something
            // that was asked for there has opened a dialog: nobody has seen it.
            self.drop_frame_input(ui.ctx());
        }
        let is_waiting = self.waits_for_dialog(ui.ctx(), None);
        if is_waiting {
            self.had_to_wait = true;
            self.drop_waiting_input(ui.ctx());
            self.prompt.stop_composing(ui.ctx(), &mut self.app);
            ui.input_mut(|input| drop(crate::keys::take_keyboard_input(input)));
        }
        // Before anything puts input of an earlier frame back. Keys act only
        // inside a frame, so a dialog that came up between two was opened by an
        // event, and nobody has seen it. One that a key opened keeps the keys
        // that follow, except for the questions that must not take them.
        let came_up_by_itself = !self.had_dialog && dialogs::is_in_front(ui.ctx(), &self.app);
        if came_up_by_itself || self.app.quit_confirm_open || dialogs::has_own_keyboard(&self.app) {
            self.drop_waiting_input(ui.ctx());
        }
        // A context-menu item chosen last frame acts on the prompt editor
        // before the prompt reads this frame's input.
        dialogs::context_menu::apply_pending(ui.ctx());
        self.take_tab_menu_keys(ui.ctx());
        self.close_menu_elsewhere(ui.ctx());
        if self.windows.has_pane(PaneId::Sessions) {
            self.leave_session_list(ui.ctx());
        }
        // Before anything else looks at the keys.
        self.split_at_tab_key(ui.ctx());
        dialogs::workflow_editor::drop_held_keys(ui.ctx(), &self.app);
        // An Esc that ends a drag on a workflow canvas or of a tab is that
        // drag's: it must not also stop the running turn or close something.
        if crate::panels::workflow_canvas::take_escape(ui.ctx()) {
            crate::dock_tabs::end_drag(ui.ctx());
            // craft-ui does this for an Esc that it sees.
            if let Some(back) = self.window_drag.take()
                && let Err(err) = self.layout.apply(back)
            {
                tracing::debug!(%err, "the pane window was not put back");
            }
        } else if !crate::dock_tabs::has_drag(ui.ctx()) {
            self.window_drag = None;
        }
        // The Diff pane's own keys, while it holds the keyboard focus, before
        // the prompt or the App can take them.
        crate::panels::diff::take_pane_keys(ui.ctx(), &mut self.app);
        // The workflow editor's keys, while it has the keyboard, before a text
        // field, the prompt or the App can take them.
        crate::panels::workflow_editor::take_pane_keys(ui.ctx(), &self.app);
        let focus = self.prepare_prompt(ui.ctx());
        if !is_waiting {
            dialogs::prepare(ui.ctx(), &mut self.app);
        }
        // While an overlay dialog (`dialogs::overlay_open`) is up, keys
        // stay with it (Esc closes the dialog, not the turn). The quit
        // confirmation is app-core's own modal: `locks_prompt` reports it, so
        // the prompt hands every key to `App::handle_key`, which serves the
        // dialog first. Those overlays are not drawn while it asks (see
        // `show`), so they hold no keys then either - otherwise Esc would reach
        // a dialog that is not on screen and the answer could not be given at
        // all. The confirmation still takes every key: it is app-core's modal,
        // served first.
        //
        // An app-core modal can also appear over an overlay that is already
        // open (a permission request arrives mid-edit), and it is drawn on top:
        // it takes the keys, not the overlay underneath, or the `y`/`a`/`n` it
        // advertises would never be read. The overlay suspends its own drawing
        // for as long (`memory_edit::show`), so it is not left taking nothing.
        //
        // A question of the workflow editor is drawn with egui's own widgets, so
        // the keys are left to those.
        if !is_waiting && !self.overlay_holds_keys(ui.ctx()) {
            self.route_keys(ui.ctx(), focus);
        }
        // A press that arrived after this frame's typing moves the caret it
        // edits only now, so the text ahead of it was edited where it was typed
        // rather than at the caret the pointer chose afterwards. The frame's own
        // presses (before the typing) were taken by `dialogs::prepare`.
        if !is_waiting {
            dialogs::apply_deferred_caret_presses(ui.ctx(), &mut self.app);
        }
        // `/quit` (or any other path that stops the app) closes the window,
        // which ends `run_gui` the same way closing the window does.
        if !self.app.is_running {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.show(ui);
        // The App cannot see the field, and a draft would take its place.
        let is_name_typed = crate::panels::workflow_editor::is_name_typed(ui.ctx());
        self.app.note_workflow_name_typed(is_name_typed);
        self.run_dialog_keys(ui.ctx());
        // The keys and the pointer are the dialog's from the next frame on.
        if dialogs::replaces_tab_menu(ui.ctx(), &self.app) {
            crate::dock_tabs::end_drag(ui.ctx());
        }
        clipboard::forward_copies(ui.ctx());
        self.had_dialog = dialogs::is_in_front(ui.ctx(), &self.app);
        self.follow_dialogs(ui.ctx());
        self.note_overlays(ui.ctx());
        // What the last clicks and keys of this frame have opened was not drawn yet.
        let front = self.front_of_main(ui.ctx());
        if front.is_some() && front != self.drawn_front {
            self.drops_input = true;
            ui.ctx().request_repaint();
        }
        self.note_focused_window(ui.ctx());
    }

    /// Whether the keys of the window being drawn are for one of the GUI's own
    /// overlays or for a question about workflows, not for the App.
    fn overlay_holds_keys(&self, ctx: &egui::Context) -> bool {
        dialogs::has_own_keyboard(&self.app)
            || (!self.app.quit_confirm_open
                && !dialogs::locks_prompt(&self.app)
                && dialogs::overlay_open(ctx))
    }

    /// Draw what lies over the window being drawn: the dialogs, and the keys that
    /// can follow the leader.
    fn show_dialogs(&mut self, ctx: &egui::Context, palette: &Palette) {
        if self.app.palette.is_some() {
            dialogs::palette::set_action_keys(ctx, self.keys.action_keys());
        }
        self.show_leader_keys(ctx, palette);
        self.show_overlays(ctx, palette);
    }

    /// The runtime the App's async work runs on, to enter for a whole frame.
    ///
    /// eframe runs the window on the process main thread, which is not a
    /// runtime thread. App methods that `tokio::spawn` or `spawn_blocking`
    /// (a session start announces its instruction files with
    /// `spawn_blocking`) panic there with "there is no reactor running"
    /// unless the runtime context is entered, so every entry point from
    /// eframe enters it for its whole duration, not only around
    /// `Handle::block_on`. `None` without attached sources.
    fn runtime(&self) -> Option<Handle> {
        self.sources.as_ref().map(|sources| sources.runtime.clone())
    }

    /// Answer every file dialog with `answer_with` instead of a native
    /// dialog (for tests and scripted runs); `None` shows native dialogs again.
    ///
    /// # Arguments
    ///
    /// * `answer_with` - the stand-in for the user's choice.
    #[doc(hidden)]
    pub fn set_file_dialog_override(&mut self, answer_with: Option<craft_dialogs::Override>) {
        self.files.set_override(answer_with);
    }

    /// The application state the shell renders.
    ///
    /// # Returns
    ///
    /// The App, including the input buffer the prompt edits.
    #[must_use]
    pub fn app(&self) -> &App {
        &self.app
    }

    /// The application state, for tests that change it between frames
    /// (e.g. to move app-core's test clock).
    ///
    /// # Returns
    ///
    /// The App the shell renders.
    #[doc(hidden)]
    pub fn app_mut(&mut self) -> &mut App {
        &mut self.app
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        // The window is gone: app-core writes the clipboard itself again.
        clipboard::stop_routing_copies();
    }
}

impl eframe::App for Shell {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // The inherent `Shell::logic` (inherent methods take precedence).
        Self::logic(self, ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let runtime = self.runtime();
        let _context = runtime.as_ref().map(Handle::enter);
        // eframe has just called `logic` for this frame.
        self.draw_frame(ui);
        // Show a dialog the ribbon queued, with the window as parent.
        self.files.show_pending(Some(frame));
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.native_menu_input(raw_input);
    }

    fn on_exit(&mut self) {
        let runtime = self.runtime();
        let _context = runtime.as_ref().map(Handle::enter);
        // Normally the close path has already run the exit steps. An exit
        // that skipped it (macOS `applicationWillTerminate:` at logout)
        // still saves what `/quit` saves.
        self.app.quit();
        self.finish_quit();
    }
}
