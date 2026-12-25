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
//! drawn there in the main window's pass (the private module `panel_windows`).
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

mod panel_windows;
mod shared;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use codemason_agent::event::Event;
use codemason_app_core::app::PanelsInWindows;
use codemason_app_core::app::cleanup::CleanupReport;
use codemason_app_core::app::{App, LogLevel, UiCommand};
use codemason_app_core::input_event::{Key, KeyInput};
use codemason_app_core::log_channel::TuiLogReceiver;
use codemason_app_core::sessions_sidebar_state;
use craft_ui::docking::{Action, DockArea, DockStyle, Layout, PanelLimits, PanelState};
use tokio::runtime::Handle;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::dialogs;
use crate::dock::{self, HiddenPanes, PaneId};
use crate::keys::{Focus, KeyRouter, default_keymap};
use crate::page::{PageStyle, page_ui};
use crate::palette::Palette;
use crate::panel_windows::{PanelWindows, TearOff};
use crate::panels::messages::MessagesView;
use crate::panels::prompt::{PromptInput, prompt_ui};
use crate::panels::queue::queue_ui;
use crate::panels::sessions::SessionsView;
use crate::panels::status_bar::status_bar_ui;
use crate::panels::workflow_tab;
use crate::platform::clipboard;
use crate::platform::files::{self, FileDialogs};
use crate::platform::menu::{self, MenuAction};
use crate::platform::window::WindowGeometry;
use crate::ribbon::{RibbonAction, RibbonState, ribbon_ui, title_strip_ui};
use crate::theme::ThemeApplier;
use panel_windows::{ClosedWindow, panel_body, tab_title};
pub use shared::SharedShell;

/// Most log records moved into the app per frame, so a burst cannot stall
/// a frame (the terminal frontend uses the same limit).
const LOG_DRAIN_LIMIT: usize = 50;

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
    /// The panes that have a window of their own.
    windows: PanelWindows,
    /// The tab of the left column whose window was closed, until its panel is
    /// turned on.
    came_back: Option<PaneId>,
    /// What to do about the keyboard of the workflow's window when that is drawn
    /// next: [`workflow_tab::keyboard`] acts on the window that is being drawn.
    workflow_call: Option<fn(&egui::Context, &mut App)>,
    /// The actions without a key press that were asked for in a panel window.
    /// They run in the next frame of the main one.
    window_actions: Vec<String>,
    /// The panel windows that were closed, until the same time.
    closed_windows: Vec<ClosedWindow>,
    /// The panes whose windows go away in this frame of the main window.
    removed_windows: Vec<PaneId>,
    /// Whether [`Self::logic`] has run since the last frame of the main window. In
    /// the pass of a panel window that means that the desktop does not draw it.
    awaits_frame: bool,
    /// Whether the panel windows have called for the main one since then.
    has_called_main: bool,
    /// Whether a dialog stopped the panel windows at the end of the last frame.
    blocked_windows: bool,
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
            came_back: None,
            workflow_call: None,
            window_actions: Vec::new(),
            closed_windows: Vec::new(),
            removed_windows: Vec::new(),
            awaits_frame: false,
            has_called_main: false,
            blocked_windows: false,
            window_drag: None,
            close_keys: Vec::new(),
            left_tab_keys: Vec::new(),
            theme: ThemeApplier::default(),
            files: FileDialogs::new(),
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
                Some(MenuAction::Cron) => dialogs::cron::open(ctx, &self.app),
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
        let menus_enabled = !dialogs::locks_prompt(&self.app);
        let mut chosen = None;
        let title = self.window_title();
        let frame = &self.frame;
        egui::Panel::top("title_strip").show(ui, |ui| {
            // The caption buttons stay usable while a modal asks.
            chosen = title_strip_ui(ui, &palette, &title, menus_enabled, frame);
        });
        let was_collapsed = self.ribbon.collapsed;
        egui::Panel::top("ribbon").show(ui, |ui| {
            ui.add_enabled_ui(menus_enabled, |ui| {
                chosen = ribbon_ui(ui, &palette, &mut self.ribbon, &self.app).or(chosen);
            });
        });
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
        if !self.windows.contains(PaneId::Workflow) {
            crate::panels::workflow::follow_pointer(ui.ctx());
        }
        let mut sessions_rect = None;
        egui::CentralPanel::default().show(ui, |ui| {
            sessions_rect = self.show_dock(ui, &palette);
            self.windows.follow_raised(ui.ctx());
            self.show_tab_menu(ui.ctx(), &palette);
        });
        workflow_tab::keyboard::hold(ui, &self.app);
        if self.app.palette.is_some() {
            dialogs::palette::set_action_keys(ui.ctx(), self.keys.action_keys());
        }
        // The leader waits for its second key: after a moment, list the keys.
        let now = ui.input(|i| i.time);
        if let Some(waited) = self.keys.leader_waited(now) {
            if waited >= dialogs::which_key::WHICH_KEY_DELAY {
                dialogs::which_key::show(ui.ctx(), &palette, &self.keys.leader_entries());
            }
            // Wake to show the popup, and to end the wait at its timeout.
            let next = if waited < dialogs::which_key::WHICH_KEY_DELAY {
                dialogs::which_key::WHICH_KEY_DELAY - waited
            } else {
                (self.keys.leader_timeout() - waited).max(0.0) + 0.01
            };
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(next));
        }
        // The quit confirmation is the outermost modal, so it is drawn in
        // place of every overlay that would otherwise paint over it or take
        // the keys it needs. Their state is untouched and they come back when
        // the question is answered. The same goes for a question of the
        // workflow editor.
        let is_asking =
            self.app.quit_confirm_open || dialogs::workflow_editor::is_in_front(&self.app);
        if !is_asking {
            dialogs::diff_view::show(ui.ctx(), &mut self.app, &palette);
            dialogs::about::show(ui.ctx(), &palette);
            dialogs::code_index::show(ui.ctx(), &self.app, &palette);
            if let Some(goal) = dialogs::swarm::show(ui.ctx(), &palette) {
                self.app.start_swarm(&goal, None);
            }
            if dialogs::wrap_it::show(ui.ctx(), &palette) {
                self.run_wrap_it(ui.ctx());
            }
            if dialogs::review_it::show(ui.ctx(), &palette) {
                self.run_review_it(ui.ctx());
            }
            if let Some(choice) = dialogs::cleanup::show(ui.ctx(), &palette) {
                self.run_cleanup(ui.ctx(), choice);
            }
            if let Some(request) = dialogs::cron::show(ui.ctx(), &self.app, &palette) {
                self.run_cron_request(ui.ctx(), request);
            }
            dialogs::websearch::show(ui.ctx(), &mut self.app, &palette);
            dialogs::dirs::show(ui.ctx(), &mut self.app, &palette);
            dialogs::websearch_test::show(ui.ctx(), &palette);
            // The trust-folder confirmation is drawn last of the File-tab
            // dialogs so it sits above the Dirs dialog it may have been
            // reached through.
            if let Some((folder, intent)) =
                dialogs::trust_folder::show(ui.ctx(), &mut self.app, &palette)
            {
                files::run_trusted(&mut self.app, intent, &folder);
            }
            dialogs::reviews::show(ui.ctx(), &mut self.app, &palette);
            dialogs::workflow_cancel::show(ui.ctx(), &mut self.app, &palette);
            if let Some(spec) = dialogs::spec_create::show(ui.ctx(), &palette)
                && let Some(sources) = self.sources.as_ref()
            {
                sources.runtime.block_on(self.app.spec_create_from_menu(
                    &spec.name,
                    &spec.requirement,
                    spec.from_research,
                    spec.folder,
                ));
            }
            if let Some(pick) = dialogs::spec_implement::show(ui.ctx(), &palette)
                && let Some(sources) = self.sources.as_ref()
            {
                sources
                    .runtime
                    .block_on(self.app.spec_impl_from_menu(&pick.id));
            }
            if let Some(create) = dialogs::research_create::show(ui.ctx(), &palette) {
                self.app.research_create_from_menu(&create);
            }
            if let Some(action) = dialogs::research_list::show(ui.ctx(), &self.app) {
                // The row's action is app-core's own backend, so it runs the
                // same `/research update`, `continue`, `open`, `archive`,
                // `unarchive` or `delete` a typed command runs - with the item's name as a
                // value, never as command text. Open folder and Copy path are
                // the window's own.
                match action.kind {
                    dialogs::research_list::ResearchActionKind::Update => {
                        self.app.research_update_from_menu(&action.name);
                    }
                    dialogs::research_list::ResearchActionKind::Track { folder } => {
                        if !self.app.research_refuse_elsewhere(&action.name, &folder) {
                            self.app.research_track_from_menu(&action.name);
                        }
                    }
                    dialogs::research_list::ResearchActionKind::Continue(follow_up) => {
                        self.app
                            .research_continue_from_menu(&action.name, follow_up.as_deref());
                    }
                    dialogs::research_list::ResearchActionKind::View => {
                        self.app.research_open_from_menu(&action.name);
                    }
                    dialogs::research_list::ResearchActionKind::ViewDeck(path) => {
                        self.app.research_open_deck_from_menu(&action.name, &path);
                    }
                    dialogs::research_list::ResearchActionKind::Manage(manage) => {
                        self.app.research_manage_from_menu(&action.name, manage);
                    }
                    dialogs::research_list::ResearchActionKind::Export(format) => {
                        self.app.research_export_from_menu(&action.name, format);
                    }
                    dialogs::research_list::ResearchActionKind::Schedule {
                        cadence,
                        notify_always,
                    } => {
                        self.app.status =
                            match self
                                .app
                                .research_schedule(&action.name, &cadence, notify_always)
                            {
                                Ok(line) | Err(line) => line,
                            };
                    }
                    dialogs::research_list::ResearchActionKind::Move(collection) => {
                        self.app
                            .research_move_from_menu(&action.name, collection.as_deref());
                    }
                    dialogs::research_list::ResearchActionKind::SaveCollection(collection) => {
                        match self.app.research_collection_save(&collection) {
                            Ok(()) => {
                                dialogs::research_list::close_collection_editor(ui.ctx());
                                dialogs::research_list::refresh_collections(ui.ctx(), &self.app);
                            }
                            Err(e) => dialogs::research_list::collection_save_failed(ui.ctx(), &e),
                        }
                    }
                    dialogs::research_list::ResearchActionKind::DeleteCollection => {
                        match self.app.research_collection_delete(&action.name) {
                            Ok(()) => {
                                dialogs::research_list::close_collection_editor(ui.ctx());
                                dialogs::research_list::refresh_collections(ui.ctx(), &self.app);
                            }
                            Err(e) => dialogs::research_list::collection_save_failed(ui.ctx(), &e),
                        }
                    }
                    dialogs::research_list::ResearchActionKind::Unschedule => {
                        self.app.status = match self.app.research_unschedule(&action.name) {
                            Ok(line) | Err(line) => line,
                        };
                    }
                    dialogs::research_list::ResearchActionKind::OpenFolder => {
                        let folder = self.app.cwd_path.join("research").join(&action.name);
                        ui.ctx()
                            .open_url(egui::OpenUrl::new_tab(crate::image_load::file_uri(&folder)));
                    }
                    dialogs::research_list::ResearchActionKind::CopyPath => {
                        let folder = self.app.cwd_path.join("research").join(&action.name);
                        ui.ctx().copy_text(folder.display().to_string());
                    }
                }
            }
            if !dialogs::research_list::is_open(ui.ctx()) {
                self.app.close_research_list();
            }
            if let Some(pick) = dialogs::template::show(ui.ctx(), &palette) {
                self.app
                    .apply_template(&pick.name, &pick.text, &pick.placeholders);
            }
            // The Memory pane's editor saves through the App, so it is drawn
            // here, where the App can be borrowed mutably: the pane that opens
            // it was drawn earlier in this frame, so the click that opened it
            // shows the dialog at once.
            dialogs::memory_edit::show(ui.ctx(), &mut self.app);
        }
        dialogs::show(ui.ctx(), &mut self.app);
        // The Cleanup pass is stepped and drawn after every other dialog, so its
        // progress and completion modals are the frontmost thing on screen while
        // folders are being removed. One modal at a time: the frame that chose
        // Delete belongs to the Cleanup dialog, the next to the pass.
        if !is_asking && !self.pump_cleanup(ui.ctx()) {
            dialogs::cleanup_progress::show(ui.ctx(), &palette);
        }
        if !is_asking {
            dialogs::image_view::show(ui.ctx(), &palette);
        }
        if matches!(self.frame, craft_window::policy::Frame::Integrated(_)) {
            crate::title_bar::resize_edges(ui.ctx());
        }
        #[cfg(target_os = "macos")]
        if matches!(self.frame, craft_window::policy::Frame::Inset(_)) {
            craft_window::title_bar::sync_movable(ui.ctx(), &mut self.movable_applied);
        }
        self.unfocus_sidebar_on_press_outside(ui.ctx(), sessions_rect);
        self.run_close_keys(ui.ctx());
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

    /// Hide or show the dock's panes to match the App's flags. A pane that has a
    /// window of its own is not in the dock.
    fn sync_panes(&mut self, ctx: &egui::Context) {
        let (app, windows, came_back) = (&self.app, &self.windows, self.came_back);
        let sidebar_was_front = self.layout.panel_state(&PaneId::Sessions) == PanelState::Front;
        let shown_before: BTreeSet<PaneId> = PaneId::ALL
            .into_iter()
            .filter(|pane| self.layout.contains(pane))
            .collect();
        match dock::sync_visibility(&mut self.layout, &mut self.hidden, |pane| {
            !windows.contains(pane) && (dock::pane_wanted(app, pane) || came_back == Some(pane))
        }) {
            Ok(true) => {
                self.layout_dirty = true;
                ctx.request_repaint();
                // A pane that has just come back fades in.
                let now = ctx.input(|i| i.time);
                for pane in PaneId::ALL {
                    if self.layout.contains(&pane) && !shown_before.contains(&pane) {
                        self.opened.insert(pane, now);
                    }
                }
                // A pane toggled on in the focused sidebar's tab group (Alt+I,
                // Alt+M) is now in front of it. The TUI shows both side by
                // side; here the new pane stays in front and the sidebar gives
                // up the keyboard, as a press outside it does, so keys never
                // go to a covered pane.
                if self.app.sidebar.focused
                    && sidebar_was_front
                    && self.layout.panel_state(&PaneId::Sessions) == PanelState::Open
                {
                    sessions_sidebar_state::unfocus(&mut self.app);
                }
            }
            Ok(false) => {}
            Err(err) => tracing::warn!(%err, "dock visibility sync failed"),
        }
    }

    /// Bring the dock and the panel windows in line with the App: which panes
    /// are shown, which are in front, and what was asked for since the last frame.
    fn sync_dock(&mut self, ctx: &egui::Context) {
        self.raise_wanted_panels(ctx);
        if !self.app.diff_pane.shown {
            self.windows.remove(PaneId::Diff);
        }
        self.sync_panes(ctx);
        // Before the request for the workflow: a run that starts in a session
        // that has just been opened is shown.
        if let Some(request) = self.app.take_transcript_request() {
            self.bring_to_front(ctx, PaneId::Messages);
            // A person who goes through the sessions in the sidebar stays there.
            if !(self.app.sidebar.focused && self.app.sidebar.visible) {
                if request.gets_keyboard {
                    self.raise_main_from_window(ctx);
                    workflow_tab::keyboard::give_up(ctx, &mut self.app);
                } else {
                    let workflow = self.layout.panel_state(&PaneId::Workflow);
                    let is_covered =
                        workflow != PanelState::Front && !self.windows.contains(PaneId::Workflow);
                    workflow_tab::keyboard::give_up_unless_typing(ctx, &mut self.app, is_covered);
                }
            }
        }
        self.follow_workflow_request(ctx);
        // Jump to the end, and the research chip.
        if crate::panels::messages::is_scroll_requested(ctx) {
            self.bring_to_front(ctx, PaneId::Messages);
        }
        let is_front = |pane| self.layout.panel_state(&pane) == PanelState::Front;
        if !is_front(PaneId::Messages) {
            dialogs::context_menu::clear_transcript_area(ctx);
        }
        let windows = &self.windows;
        self.app.note_workflow_tab_front(
            is_front(PaneId::Workflow) || windows.contains(PaneId::Workflow),
        );
        self.app.note_panels_in_windows(PanelsInWindows {
            context: windows.contains(PaneId::Context),
            autofix: windows.contains(PaneId::Autofix),
            log: windows.contains(PaneId::Log),
        });
        // A layout loaded with the sidebar hidden kept the fixed tabs where
        // they were; pin them as soon as the sidebar is back.
        let is_away = |pane| windows.contains(pane);
        match dock::pin_left_tabs_except(&mut self.layout, &mut self.hidden, is_away) {
            Ok(true) => {
                self.layout_dirty = true;
                ctx.request_repaint();
            }
            Ok(false) => {}
            Err(err) => tracing::debug!(%err, "fixed tabs not pinned"),
        }
        self.front_key_panes(ctx);
        self.sync_pinned_tabs(ctx);
    }

    /// Bring the workflow to the front if something has asked for it.
    fn follow_workflow_request(&mut self, ctx: &egui::Context) {
        if let Some(request) = self.app.take_workflow_tab_request() {
            if request.gets_keyboard || !self.windows.contains(PaneId::Workflow) {
                self.bring_to_front(ctx, PaneId::Workflow);
            } else if self.app.workflow_question().is_some() {
                // Work that a person has started ends with it, perhaps after they
                // went to another program. It is asked in the main window.
                self.windows.raise_main(ctx);
            } else if !dialogs::blocks_panel_windows(ctx, &self.app) {
                // It came up by itself: the person may be typing elsewhere.
                self.windows.call_for(ctx, PaneId::Workflow);
            }
            if request.gets_keyboard {
                if !self.windows.contains(PaneId::Workflow) {
                    self.raise_main_from_window(ctx);
                }
                self.in_workflow_window(ctx, workflow_tab::keyboard::request);
            }
        }
    }

    /// Bring `pane` to the front of its tab group, and its window, if it was
    /// moved to one, before the others.
    fn bring_to_front(&mut self, ctx: &egui::Context, pane: PaneId) {
        self.raise_panel(ctx, pane);
        match dock::bring_to_front(&mut self.layout, pane) {
            Ok(true) => {
                self.layout_dirty = true;
                ctx.request_repaint();
            }
            Ok(false) => {}
            Err(err) => tracing::debug!(?pane, %err, "pane not brought to front"),
        }
        if self.layout.contains(&pane) {
            self.raised = Some(pane);
        }
    }

    /// Go to the transcript or to the workflow: its tab comes to the front, and
    /// what is typed goes to the prompt or to the workflow.
    fn go_to_tab(&mut self, ctx: &egui::Context, tab: PaneId) {
        self.bring_to_front(ctx, tab);
        if !self.windows.contains(tab) {
            self.raise_main_from_window(ctx);
        }
        if tab == PaneId::Workflow {
            self.in_workflow_window(ctx, workflow_tab::keyboard::take);
        } else {
            workflow_tab::keyboard::give_up(ctx, &mut self.app);
        }
        ctx.request_repaint();
    }

    /// Keep the left column's front tab in step with the App's panel flags.
    ///
    /// A flag app-core changed (`Alt+C`, `Alt+L`, `Alt+I`, `Alt+M`,
    /// `/log`, ...) brings its tab to the front, so the panel it
    /// turned on is the one the column shows; turning a panel off hands the
    /// front back to the sessions sidebar. The other direction - a tab the
    /// user picked - is handled where the click is applied
    /// (`show_dock`/`tab_click_keys`), so the panel a click turns on is the
    /// one seen in that same frame. app-core's hide side effects (dropping a
    /// pane's selection and context menu, the status line) run through
    /// `App::handle_key` with the panel's own toggle chord.
    fn sync_pinned_tabs(&mut self, ctx: &egui::Context) {
        let wanted = dock::shown_left_tab(&self.app);
        if wanted != self.left_tab_shown {
            if wanted.is_some() && self.app.sidebar.focused {
                // The sidebar would take the front back next frame
                // (`front_key_panes`); it gives up the keyboard as when
                // another pane covers it.
                sessions_sidebar_state::unfocus(&mut self.app);
            }
            let target = wanted.unwrap_or(PaneId::Sessions);
            if self.layout.contains(&target) {
                match dock::bring_to_front(&mut self.layout, target) {
                    Ok(true) => {
                        self.layout_dirty = true;
                        ctx.request_repaint();
                    }
                    Ok(false) => {}
                    Err(err) => tracing::debug!(?target, %err, "left tab not synced"),
                }
            }
        }
        self.left_tab_shown = dock::shown_left_tab(&self.app);
    }

    /// Bring a pane app-core has just started sending the keyboard to to
    /// the front of its tab group, and keep the sessions sidebar in front
    /// while it has the keyboard (it shares a group with Memory; the TUI
    /// never covers it).
    fn front_key_panes(&mut self, ctx: &egui::Context) {
        let takes: BTreeSet<PaneId> = PaneId::ALL
            .into_iter()
            .filter(|pane| dock::pane_takes_keys(&self.app, *pane))
            .collect();
        let mut front: Vec<PaneId> = takes
            .iter()
            .copied()
            .filter(|pane| !self.key_panes.contains(pane) && *pane != PaneId::Sessions)
            .collect();
        // The sidebar goes last, so it wins a group it shares.
        if takes.contains(&PaneId::Sessions) {
            front.push(PaneId::Sessions);
        }
        for pane in front {
            match dock::bring_to_front(&mut self.layout, pane) {
                Ok(true) => {
                    self.layout_dirty = true;
                    ctx.request_repaint();
                }
                Ok(false) => {}
                Err(err) => tracing::debug!(?pane, %err, "pane not brought to front"),
            }
        }
        self.key_panes = takes;
    }

    /// Draw the dock and apply what the user did to it; returns the
    /// sessions sidebar's rectangle when it was drawn.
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

    /// Run a ribbon or quick access command, as the native menu runs its
    /// commands: a key press through `App::handle_key`, a UI operation
    /// through `App::run_ui_command` (never as `/<command>` text, so it takes
    /// effect instead of being queued behind a running turn), a panel toggle
    /// as its keymap command's key press, and a file dialog through the
    /// window's dialogs. Without attached sources there is no runtime, so key
    /// presses and commands are dropped.
    fn run_ribbon_action(&mut self, ctx: &egui::Context, action: RibbonAction) {
        let menu_action = match action {
            RibbonAction::Files(intent) => {
                let start = &self.app.cwd_path;
                let start = (!start.as_os_str().is_empty()).then_some(start.as_path());
                self.files.ask(intent, start);
                return;
            }
            RibbonAction::Menu(menu_action) => menu_action,
        };
        match menu_action {
            // A dialog opens from egui memory alone, so it needs no runtime:
            // the window still answers its ribbon before it is wired up.
            MenuAction::About => dialogs::about::open(ctx),
            MenuAction::CodeIndex => dialogs::code_index::open(ctx),
            MenuAction::Swarm => dialogs::swarm::open(ctx),
            MenuAction::Cleanup => dialogs::cleanup::open(ctx, &self.app),
            MenuAction::Cron => dialogs::cron::open(ctx, &self.app),
            MenuAction::Websearch => dialogs::websearch::open_for_app(ctx, &self.app),
            MenuAction::Dirs => dialogs::dirs::open_for_app(ctx, &self.app),
            MenuAction::WebsearchTest => {
                // The probe is a live network test, so it needs the runtime the
                // window's sources carry; without one the dialog says so.
                let runtime = self.runtime();
                dialogs::websearch_test::open(ctx, runtime.as_ref());
            }
            MenuAction::Reviews => dialogs::reviews::open_for_app(ctx, &self.app),
            MenuAction::SpecCreate => dialogs::spec_create::open(ctx),
            MenuAction::SpecImplement => {
                let specs_root = self.app.cwd_path.join("specs");
                dialogs::spec_implement::open(ctx, &specs_root);
            }
            MenuAction::ResearchCreate => {
                dialogs::research_create::open(ctx, self.app.research_create_context());
            }
            MenuAction::Command(UiCommand::Template) => {
                // The template picker needs a name, so it asks for one.
                dialogs::template::open(ctx, &self.app);
            }
            MenuAction::Command(UiCommand::WrapIt) => {
                // Wrap it commits, pushes and opens a request, so it asks first
                // (`dialogs::wrap_it::show` runs it once the answer is yes).
                dialogs::wrap_it::open(ctx);
            }
            MenuAction::Command(UiCommand::ReviewIt) => {
                // Review it posts a review on the bound request, so it asks first
                // (`dialogs::review_it::show` runs it once the answer is yes).
                dialogs::review_it::open(ctx);
            }
            // Everything below runs an App method, which `tokio::spawn`s, so
            // it needs the runtime the window's sources carry.
            MenuAction::Key(key) => {
                let Some(runtime) = self.runtime() else {
                    tracing::debug!(?action, "ribbon command not run");
                    return;
                };
                // A chosen command: the ribbon's Stop is an Esc.
                self.app.esc_stops_turn = true;
                runtime.block_on(self.app.handle_key(key));
            }
            MenuAction::Command(command) => {
                let Some(runtime) = self.runtime() else {
                    tracing::debug!(?action, "ribbon command not run");
                    return;
                };
                runtime.block_on(self.app.run_ui_command(command));
            }
            MenuAction::SpecList => {
                let Some(runtime) = self.runtime() else {
                    tracing::debug!(?action, "ribbon command not run");
                    return;
                };
                runtime.block_on(self.app.spec_list_from_menu());
            }
            MenuAction::ResearchList => dialogs::research_list::open(ctx, &mut self.app),
            MenuAction::ResearchCancel => {
                self.app.cancel_latest_research_run();
            }
        }
        ctx.request_repaint();
    }

    /// Run the status-bar service chip's toggle as the ribbon runs its commands.
    fn run_service_command(&mut self, ctx: &egui::Context, command: UiCommand) {
        self.run_ribbon_action(ctx, RibbonAction::Menu(MenuAction::Command(command)));
    }

    /// Answer the Cron dialog's request, and tell the dialog what happened.
    ///
    /// Each request is app-core's own backend (`App::cron_add`,
    /// `App::cron_set_enabled`, `App::cron_run_now`, `App::cron_delete`), so a
    /// click in the dialog changes the same `cron_events` rows `/cron add`,
    /// `/cron remove`, `/cron enable` and `/cron disable` change, and the
    /// entries and their state are the persisted ones rather than a copy the
    /// window keeps. The dialog is then re-read
    /// ([`dialogs::cron::reload`]), so its cards are the stored rows and the
    /// outcome is on screen beside them.
    ///
    /// **Run now** spawns an agent run, which needs the runtime the window's
    /// sources carry. Without them it reports that rather than appearing to
    /// have started a run.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the frame's context.
    /// * `request` - what the dialog asked for.
    fn run_cron_request(&mut self, ctx: &egui::Context, request: dialogs::cron::CronRequest) {
        use dialogs::cron::CronRequest;
        let outcome = match request {
            // The dialog has closed itself; the viewer opens in its place.
            CronRequest::OpenReport(name) => {
                self.app.research_open_from_menu(&name);
                ctx.request_repaint();
                return;
            }
            CronRequest::Add {
                id,
                agent,
                schedule,
                prompt,
                reset_session,
            } => self
                .app
                .cron_add(&id, &agent, &schedule, &prompt, reset_session),
            CronRequest::SetEnabled { id, enabled } => self.app.cron_set_enabled(&id, enabled),
            CronRequest::SetResetSession { id, reset_session } => {
                self.app.cron_set_reset_session(&id, reset_session)
            }
            CronRequest::Delete(id) => self.app.cron_delete(&id),
            CronRequest::Run(id) => match self.runtime() {
                Some(runtime) => runtime.block_on(self.app.cron_run_now(&id)),
                None => {
                    Err("The window's runtime is not attached, so no run was started.".to_string())
                }
            },
        };
        dialogs::cron::reload(ctx, &self.app, outcome);
        ctx.request_repaint();
    }

    /// Run the **Review it** command, now that its confirmation was answered.
    ///
    /// The command itself is app-core's (`App::review_it` through
    /// `App::run_ui_command`), so the answer reaches the same backend as `/review`
    /// with no argument, and turns reviews on first when they are off; the
    /// difference is only that the person said yes first. Without attached
    /// sources there is no runtime to run it on, so nothing runs.
    fn run_review_it(&mut self, ctx: &egui::Context) {
        let Some(sources) = self.sources.as_ref() else {
            tracing::debug!("review it not run");
            return;
        };
        sources
            .runtime
            .block_on(self.app.run_ui_command(UiCommand::ReviewIt));
        ctx.request_repaint();
    }

    /// Run the **Wrap it** command, now that its confirmation was answered.
    ///
    /// The command itself is app-core's ([`App::wrap_it`] through
    /// `App::run_ui_command`), so the click that answers the dialog reaches the
    /// same backend as the ribbon entry would have; the difference is only that
    /// the person said yes first. Without attached sources there is no runtime
    /// to run it on, so nothing runs.
    fn run_wrap_it(&mut self, ctx: &egui::Context) {
        let Some(sources) = self.sources.as_ref() else {
            tracing::debug!("wrap it not run");
            return;
        };
        sources
            .runtime
            .block_on(self.app.run_ui_command(UiCommand::WrapIt));
        ctx.request_repaint();
    }

    /// Start removing the cleanup entries the person ticked, and report what
    /// happened.
    ///
    /// The entries travel as values from the dialog, so nothing is parsed from
    /// command text and nothing is queued behind a running turn. The dialog's
    /// Force checkbox travels with them: it is the only way a protected entry - a
    /// worktree a live session uses or one with uncommitted changes, a team
    /// folder a manager drives, an open session holds or whose roster is still
    /// live - is removed ([`App::cleanup_selected_with`]). Without attached
    /// sources there is no runtime to remove them on, so nothing is removed and
    /// every ticked entry is reported as kept, naming the reason.
    ///
    /// The pass is started rather than run here: [`Self::pump_cleanup`] removes
    /// one entry per frame, so the progress modal says what is being removed
    /// instead of the window freezing until every entry is gone.
    fn run_cleanup(&mut self, ctx: &egui::Context, choice: dialogs::cleanup::CleanupChoice) {
        // The Cleanup dialog is still the modal this frame - it closes as it
        // hands over its choice - so the pass's own modal waits for the next
        // frame rather than drawing a second one beside it.
        self.cleanup_started = true;
        if self.sources.is_none() {
            let report = CleanupReport {
                removed: Vec::new(),
                skipped: choice
                    .entries
                    .iter()
                    .map(|entry| format!("{}: no runtime to remove it on", entry.label))
                    .collect(),
            };
            self.app.report_cleanup(&report);
            // Nothing was attempted, so there is a result to read and no pass
            // to watch: the completion modal says why nothing happened.
            dialogs::cleanup_progress::finish(ctx, report);
            return;
        }
        dialogs::cleanup_progress::start(ctx, self.app.cleanup_run(&choice.entries, choice.force));
    }

    /// Remove the next entry of the running Cleanup pass, and finish it into the
    /// completion modal when it has no entries left.
    ///
    /// One entry per frame: each step is a `git worktree remove` or a team
    /// folder's teardown, so the window keeps drawing between them and the
    /// progress modal is what the person sees. A pass that has work left asks
    /// for the next frame itself, so nothing else has to.
    ///
    /// # Returns
    ///
    /// `true` when the pass's modal must not be drawn this frame, because the
    /// pass was started on it and the Cleanup dialog's own frame is still the
    /// one on screen.
    fn pump_cleanup(&mut self, ctx: &egui::Context) -> bool {
        if std::mem::take(&mut self.cleanup_started) {
            ctx.request_repaint();
            return true;
        }
        let Some(mut run) = dialogs::cleanup_progress::take_run(ctx) else {
            return false;
        };
        // `run_cleanup` never starts a pass without a runtime; keeping it here
        // rather than dropping it means such a caller reports rather than hangs.
        let Some(sources) = self.sources.as_ref() else {
            dialogs::cleanup_progress::keep_run(ctx, run);
            return false;
        };
        if !run.is_finished() {
            sources
                .runtime
                .block_on(self.app.cleanup_run_step(&mut run));
        }
        if run.is_finished() {
            let report = run.into_report();
            self.app.report_cleanup(&report);
            dialogs::cleanup_progress::finish(ctx, report);
        } else {
            dialogs::cleanup_progress::keep_run(ctx, run);
            ctx.request_repaint();
        }
        false
    }

    fn show_dock(&mut self, ui: &mut egui::Ui, palette: &Palette) -> Option<egui::Rect> {
        let mut style = DockStyle::from_ui(ui);
        m3_dock_style(&mut style, palette);
        let mut sessions_rect = None;
        let now = ui.input(|i| i.time);
        let fade = crate::material::motion_time(ui.ctx());
        // The left column's tabs do not get craft-ui's menu: their strip is
        // recorded again below, from whichever of its panes draws a body.
        crate::dock_tabs::install(ui.ctx());
        crate::dock_tabs::clear_strip(ui.ctx());
        let raised = self.raised.take();
        // Under a dialog no tab gets a window.
        let can_tear_off = !dialogs::replaces_tab_menu(ui.ctx(), &self.app);
        let mut go_to = None;
        let Self {
            app,
            messages,
            sessions,
            layout,
            opened,
            ..
        } = self;
        // Every title is built here, once per frame, because the dock asks for a
        // label through an `Fn` closure.
        let is_covered = layout.panel_state(&PaneId::Messages) != PanelState::Front;
        let titles: BTreeMap<PaneId, String> = PaneId::ALL
            .into_iter()
            .map(|pane| (pane, tab_title(app, pane, is_covered)))
            .collect();
        let title = |pane: &PaneId| titles.get(pane).cloned().unwrap_or_default();
        let dock_layer = ui.layer_id();
        let asked = RefCell::new(None);
        let mut content =
            crate::dock_tabs::TabTitles::new(&title, |ui: &mut egui::Ui, pane: &PaneId| {
                // The strip is the tab row above the body craft-ui gives the
                // shown pane, so only the panes of the left column record it.
                if *pane == PaneId::Sessions || pane.is_left_tab() {
                    let body = ui.max_rect();
                    crate::dock_tabs::set_strip(
                        ui.ctx(),
                        ui.layer_id(),
                        egui::Rect::from_min_max(
                            egui::pos2(body.left(), body.top() - style.tab_height),
                            egui::pos2(body.right(), body.top()),
                        ),
                    );
                }
                // A pane that has just come back fades in.
                if let Some(&start) = opened.get(pane) {
                    match crate::material::fade_in_opacity(now - start, fade) {
                        Some(opacity) => {
                            ui.set_opacity(opacity);
                            ui.ctx().request_repaint();
                        }
                        None => {
                            opened.remove(pane);
                        }
                    }
                }
                match pane {
                    PaneId::Messages => {
                        page_ui(ui, palette, PageStyle::Page, |ui| {
                            messages_body(ui, app, messages, palette);
                        });
                    }
                    PaneId::Prompt => {
                        page_ui(ui, palette, PageStyle::Field, |ui| {
                            queue_ui(ui, app);
                            prompt_ui(ui, app);
                        });
                    }
                    PaneId::Sessions => {
                        crate::material::sheet::drawer_style(ui.style_mut(), palette);
                        sessions.show(ui, app, palette);
                        sessions_rect = Some(ui.max_rect());
                    }
                    PaneId::Queue => placeholder(ui, *pane),
                    PaneId::Workflow => {
                        // What a field clears its border with, behind its label.
                        let surface = if ui.layer_id() == dock_layer {
                            palette.m3.surface_container_low
                        } else {
                            palette.m3.surface_container_high
                        };
                        ui.visuals_mut().panel_fill = crate::palette::rgb(surface);
                        panel_body(ui, app, *pane, palette);
                    }
                    PaneId::Log
                    | PaneId::Tasks
                    | PaneId::Memory
                    | PaneId::Context
                    | PaneId::Autofix
                    | PaneId::Diff => panel_body(ui, app, *pane, palette),
                }
            });
        if can_tear_off {
            content = content.with_tear_off(&asked, palette);
        }
        let ctx = ui.ctx().clone();
        let mut area = DockArea::new(crate::dock_tabs::dock_id());
        if let Some(pane) = raised {
            area = area.raise_panel(pane);
        }
        let output = area.show_customized(
            ui,
            layout,
            &style,
            title,
            |pane: &PaneId| crate::dock_tabs::permissions(&ctx, layout, *pane),
            |_| PanelLimits::default(),
            &mut content,
        );
        if let Some(err) = output.error {
            tracing::warn!(%err, "dock layout not drawn");
        }
        // The prompt pane is as tall as its field, so the field's bottom
        // stays level with the panes beside it and only its top moves.
        if let Some(height) = crate::page::field_height(ui.ctx())
            && dock::fit_prompt(&mut self.layout, height)
        {
            self.layout_dirty = true;
            ui.ctx().request_repaint();
        }
        for action in output.actions {
            match action {
                // The App's flag owns visibility: hide the pane through
                // app-core, and the next sync hides it where it is.
                Action::Close { panel } => {
                    if let Some(key) = dock::close_in_app(&mut self.app, panel) {
                        self.close_keys.push(key);
                    }
                    ui.ctx().request_repaint();
                }
                other => {
                    let activated = match other {
                        Action::Activate { panel } => Some(panel),
                        _ => None,
                    };
                    if let Action::MoveFloating { panel, .. } = &other
                        && self.window_drag.is_none()
                    {
                        self.window_drag = crate::dock_tabs::place_of_window(&self.layout, *panel);
                    }
                    // The dock draws the fixed tabs as if they could be moved.
                    // With the real permissions, a drop on the top or bottom edge
                    // makes a row in the centre column only, as its preview shows.
                    // With craft-ui's defaults the row went over the whole window,
                    // the sidebar included.
                    match self
                        .layout
                        .apply_with_permissions(other, |pane| pane.permissions())
                    {
                        Ok(_) => self.layout_dirty = true,
                        Err(err) => tracing::debug!(%err, "dock action rejected"),
                    }
                    // A tab picked in the left column turns its panel on (or,
                    // picked for the sidebar, turns the panel off) in the same
                    // frame, so the panel the user is looking at is the one the
                    // flags say. See `sync_pinned_tabs` for the hide side
                    // effects the toggle chords carry.
                    if let Some(PaneId::Messages | PaneId::Workflow) = activated {
                        go_to = activated;
                    }
                    if activated.is_some() {
                        self.left_tab_keys
                            .push(tab_click_keys(&self.layout, &self.app));
                    }
                }
            }
        }
        if let Some(tab) = go_to {
            self.go_to_tab(ui.ctx(), tab);
        }
        if let Some(tear) = asked.take() {
            self.tear_off(ui.ctx(), tear);
        }
        sessions_rect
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

    /// Save a changed layout to the layout file once no pointer button is
    /// held, or at once when the window is asked to close.
    fn save_layout_when_due(&mut self, ctx: &egui::Context) {
        if !self.layout_dirty {
            return;
        }
        if self.layout_file.is_none() {
            return;
        }
        let closing = ctx.input(|i| i.viewport().close_requested()) || !self.app.is_running;
        if !closing && ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        self.save_layout();
    }

    /// Save the layout to the layout file, if there is one.
    fn save_layout(&mut self) {
        let Some(path) = self.layout_file.as_ref() else {
            return;
        };
        // The windows are not opened again, so their tabs are saved as docked.
        let mut away = self.windows.panes();
        away.retain(|pane| dock::pane_wanted(&self.app, *pane));
        let (layout, hidden) = dock::with_panes_back(&self.layout, &self.hidden, &away);
        if let Err(err) = dock::save_dock(path, &layout, &hidden) {
            tracing::warn!(path = %path.display(), %err, "cannot save GUI layout");
        }
        self.layout_dirty = false;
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

    /// The work that must go on whether or not the window is shown: drain
    /// the agent events and log records into the App, run app-core's
    /// housekeeping pass and the App's timers, and keep a wake scheduled for
    /// the next pass.
    ///
    /// eframe calls `eframe::App::logic` before every frame and, while the
    /// window is minimised or hidden (when it runs no frame at all), on
    /// every requested repaint, at most every 100 ms for an invisible
    /// window. While background work is outstanding the pass requests the
    /// next wake (at most `HOUSEKEEPING_INTERVAL` away), and the timers
    /// request theirs, so swarm unblocking and completion, autopilot,
    /// timed-question defaults and the history flush keep going while the
    /// window is hidden, as in the TUI. It reads no input and
    /// draws nothing.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the window's context.
    pub fn logic(&mut self, ctx: &egui::Context) {
        // Every App call below runs inside the runtime context (see
        // `Self::runtime`).
        let runtime = self.runtime();
        let _context = runtime.as_ref().map(Handle::enter);
        // App actions run on this thread; their clipboard writes go to the
        // window's clipboard (`forward_copies`).
        clipboard::route_copies_to_window();
        self.drain_sources(ctx);
        self.apply_file_answers(ctx);
        self.housekeeping(ctx);
        self.poll_timers(ctx);
        self.external_edit.poll(ctx, &mut self.app);
        self.awaits_frame = true;
        self.wake_panel_windows(ctx);
        clipboard::forward_copies(ctx);
        if let Some(geometry) = self.geometry.as_mut() {
            geometry.track(ctx);
        }
        // Menu clicks (Quit asks the window to close, as the close button).
        self.run_native_menu(ctx);
        // A close request quits, or asks first while a turn runs.
        crate::platform::window::on_close_request(ctx, &mut self.app);
        // Ctrl+C / SIGTERM quits as `/quit` does.
        if self.app.is_running
            && self
                .shutdown_signal
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Relaxed))
        {
            self.app.quit();
        }
        // `/quit` (or any other path that stops the app) runs the exit steps
        // and closes the window.
        if !self.app.is_running {
            self.finish_quit();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        // Last, so it sees the guard's `CancelClose`: on macOS an accepted
        // close becomes `-[NSApplication terminate:]`.
        craft_quit::on_close_request(ctx);
    }

    /// Run app-core's exit steps once, whichever path quit: the same steps,
    /// in the same order, the terminal frontend runs after its loop
    /// (`App::save_on_quit`, then `App::stop_services_on_quit`), and save a
    /// changed layout and the window geometry (on macOS the process ends
    /// before another frame). Everything is saved first; then the exit
    /// safety net is armed (with [`Self::with_force_exit`]) and the services
    /// are stopped, the MCP shutdown bounded. Without attached sources there
    /// is no runtime, so the services step does not run.
    fn finish_quit(&mut self) {
        if self.quit_finished {
            return;
        }
        self.quit_finished = true;
        self.app.save_on_quit();
        if self.layout_dirty {
            self.save_layout();
        }
        if let Some(geometry) = self.geometry.as_mut() {
            geometry.save();
        }
        if self.force_exit {
            codemason_app_core::app::quit::arm_force_exit(
                codemason_app_core::app::quit::FORCE_EXIT_AFTER,
            );
        }
        if let Some(sources) = self.sources.as_ref() {
            let processor = std::sync::Arc::clone(&self.app.session_processor);
            sources.runtime.block_on(
                self.app
                    .stop_services_on_quit_within(&processor, self.quit_mcp_timeout),
            );
        }
    }

    /// Route this frame's keys and draw it (the shown half of a frame).
    fn draw_frame(&mut self, ui: &mut egui::Ui) {
        // Panels and dialogs call App methods directly (a sidebar click
        // opens a session); they run inside the runtime context too.
        let runtime = self.runtime();
        let _context = runtime.as_ref().map(Handle::enter);
        crate::label_selection::install(ui.ctx());
        self.awaits_frame = false;
        self.has_called_main = false;
        self.follow_panel_windows(ui.ctx());
        // Before anything puts input of an earlier frame back. Keys act only
        // inside a frame, so a dialog that came up between two was opened by an
        // event, and nobody has seen it. One that a key opened keeps the keys
        // that follow, except for the questions that must not take them.
        let came_up_by_itself = !self.had_dialog && dialogs::is_in_front(ui.ctx(), &self.app);
        if came_up_by_itself
            || self.app.quit_confirm_open
            || dialogs::workflow_editor::is_in_front(&self.app)
        {
            self.drop_waiting_input(ui.ctx());
        }
        // A context-menu item chosen last frame acts on the prompt editor
        // before the prompt reads this frame's input.
        dialogs::context_menu::apply_pending(ui.ctx());
        self.take_tab_menu_keys(ui.ctx());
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
        if !self.windows.contains(PaneId::Workflow) {
            crate::panels::workflow_editor::take_pane_keys(ui.ctx(), &self.app);
        }
        // An image pasted with Ctrl+V/Cmd+V is staged as Alt+V stages one.
        clipboard::attach_pasted_images(ui.ctx(), &mut self.app);
        // Ctrl+Shift+V pastes wherever Ctrl+V does, as the focused editor's
        // `Event::Paste`.
        clipboard::request_paste_for_shift_chord(ui.ctx());
        let focus = self.prompt.prepare(ui.ctx(), &mut self.app);
        dialogs::prepare(ui.ctx(), &mut self.app);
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
        let overlay_holds_keys = dialogs::workflow_editor::is_in_front(&self.app)
            || (!self.app.quit_confirm_open
                && !dialogs::locks_prompt(&self.app)
                && dialogs::overlay_open(ui.ctx()));
        if !overlay_holds_keys {
            self.route_keys(ui.ctx(), focus);
        }
        // A press that arrived after this frame's typing moves the caret it
        // edits only now, so the text ahead of it was edited where it was typed
        // rather than at the caret the pointer chose afterwards. The frame's own
        // presses (before the typing) were taken by `dialogs::prepare`.
        dialogs::apply_deferred_caret_presses(ui.ctx(), &mut self.app);
        // `/quit` (or any other path that stops the app) closes the window,
        // which ends `run_gui` the same way closing the window does.
        if !self.app.is_running {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.show(ui);
        self.run_dialog_keys(ui.ctx());
        // The keys and the pointer are the dialog's from the next frame on.
        if dialogs::replaces_tab_menu(ui.ctx(), &self.app) {
            crate::dock_tabs::end_drag(ui.ctx());
        }
        clipboard::forward_copies(ui.ctx());
        self.had_dialog = dialogs::is_in_front(ui.ctx(), &self.app);
        self.follow_dialogs(ui.ctx());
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
    /// dialog (tests and automation); `None` shows native dialogs again.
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

    /// Run app-core's background housekeeping pass (`App::housekeeping`):
    /// the polls that apply what background jobs deposited (compaction,
    /// rollback, `/swarm`, `/bench`, sub-agent launches, background
    /// sessions, store fetches, ...), gated by `HOUSEKEEPING_INTERVAL`, then
    /// the history flush. It runs on every [`Self::logic`] call, as the
    /// terminal frontend runs it every loop wake. Background jobs fill
    /// shared slots without waking anything, so while one is outstanding
    /// (`App::has_pending_work`) it asks for a wake when the next pass is
    /// due, which lands the result while the user is idle or the window is
    /// hidden; with nothing outstanding the window sleeps.
    ///
    /// It runs on the UI thread through `Handle::block_on`, like
    /// `App::handle_event`, the same pass the TUI runs on its render loop.
    /// Its awaits are short (lock `try_read`s that skip when held, small
    /// task-store writes): the one step that can run team hooks, a
    /// finalising swarm's task completions with their `TaskCompleted` hooks
    /// (30 s timeout each), runs in a job app-core spawns on the runtime,
    /// and a later pass applies its result. Without attached sources there
    /// is no runtime, so nothing runs.
    fn housekeeping(&mut self, ctx: &egui::Context) {
        let Some(sources) = self.sources.as_ref() else {
            return;
        };
        let processor = std::sync::Arc::clone(&self.app.session_processor);
        sources.runtime.block_on(self.app.housekeeping(&processor));
        // Keep the wake for the next pass only while something is
        // outstanding (`App::has_pending_work`); otherwise sleep until
        // input, an agent event (the bridge wakes the window), the next
        // timer (`Self::poll_timers`) or a periodic step.
        let due = if self.app.has_pending_work() {
            Some(self.app.housekeeping_due_at())
        } else {
            self.app.next_periodic_due()
        };
        if let Some(due) = due {
            ctx.request_repaint_after(due.saturating_duration_since(std::time::Instant::now()));
        }
    }

    /// Run the App's wall-clock timers (`App::poll_timers`: status expiry,
    /// run-cost banner, timed question) every frame, whatever is drawn, and
    /// ask for a frame when the next one is due, so they fire while the
    /// window is idle too. A timed question behind another modal still
    /// answers its default, as in the TUI.
    fn poll_timers(&mut self, ctx: &egui::Context) {
        self.app.poll_timers();
        if let Some(due) = self.app.next_timer_due() {
            ctx.request_repaint_after(due);
        }
    }

    /// Forget the input that earlier frames held back, for a dialog that it was
    /// not meant for. Nothing is held back under a dialog, so all of it was sent
    /// before the dialog was on the screen: it must not answer it, nor go
    /// anywhere else later.
    fn drop_waiting_input(&mut self, ctx: &egui::Context) {
        self.waiting_for_tab.clear();
        self.prompt.drop_deferred();
        crate::panels::workflow_editor::drop_waiting_input(ctx);
    }

    /// Give each frame only what was typed up to a key of the tabs (`Alt+1`,
    /// `Alt+2`), that key alone, or what follows it, when the tab that the person
    /// went to has the keyboard. What is left waits for the next frame.
    fn split_at_tab_key(&mut self, ctx: &egui::Context) {
        let mut kept = std::mem::take(&mut self.waiting_for_tab);
        if !kept.is_empty()
            && (self.prompt.has_deferred()
                || crate::panels::workflow_editor::has_waiting_input(ctx))
        {
            // What came before the key is not done yet, nor is perhaps the key.
            kept.extend(ctx.input_mut(crate::keys::take_keyboard_input));
            self.waiting_for_tab = kept;
            ctx.request_repaint();
            return;
        }
        // egui moves the focus for a Tab when a frame begins.
        let moves = kept.iter().rev().find_map(|event| match event {
            egui::Event::Key {
                key: egui::Key::Tab,
                pressed: true,
                modifiers,
                ..
            } if modifiers.shift_only() => Some(egui::FocusDirection::Previous),
            egui::Event::Key {
                key: egui::Key::Tab,
                pressed: true,
                modifiers,
                ..
            } if modifiers.is_none() => Some(egui::FocusDirection::Next),
            _ => None,
        });
        if let Some(direction) = moves {
            ctx.memory_mut(|m| m.move_focus(direction));
        }
        ctx.input_mut(|input| drop(input.events.splice(0..0, kept)));
        // The keys go nowhere under a dialog.
        if dialogs::is_in_front(ctx, &self.app) {
            return;
        }
        let focus = if ctx.text_edit_focused() {
            Focus::Widget {
                has_selection: false,
            }
        } else {
            Focus::Elsewhere
        };
        self.waiting_for_tab = ctx.input_mut(|input| {
            self.keys
                .split_after(input, focus, &["view.transcript", "view.workflow"])
        });
        if !self.waiting_for_tab.is_empty() {
            ctx.request_repaint();
        }
    }

    /// Route this frame's key presses to `App::handle_key`.
    ///
    /// Runs before any widget reads input, so a press that runs a keymap
    /// command is gone before the prompt sees it. While the prompt has the
    /// keyboard (`focus`), text it types stays with it (see
    /// [`KeyRouter::route`]). Without attached sources there is no runtime
    /// to drive the async handler, so the presses are left to the widgets.
    fn route_keys(&mut self, ctx: &egui::Context, focus: Focus) {
        if self.sources.is_none() {
            return;
        }
        // A pane that has the keyboard to itself: no key may change the draft,
        // which the person does not look at.
        let keeps_draft = matches!(focus, Focus::Widget { .. })
            && crate::panels::keyboard_owner::holds_all_keys(ctx);
        // Esc stops a running turn only when typed into the focused prompt.
        // egui drops the focus on Esc before the prompt is prepared, so an
        // Esc typed there arrives with the prompt focused last frame.
        let esc_stops_turn = matches!(focus, Focus::Prompt { .. })
            || ctx.memory(|m| m.had_focus_last_frame(crate::panels::prompt::prompt_id()));
        for action in self.send_keys(ctx, focus, keeps_draft, esc_stops_turn) {
            self.run_action(ctx, &action);
        }
        // An action a palette row handed to the frontend.
        while let Some(action) = self.app.take_frontend_action() {
            self.run_action(ctx, &action);
        }
    }

    /// Route the key presses of the window being drawn to `App::handle_key`.
    /// Without attached sources they are left to the widgets.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the frame's context, in the pass of that window.
    /// * `focus` - where its keyboard is.
    /// * `keeps_draft` - whether no key may change the prompt.
    /// * `esc_stops_turn` - whether Esc stops a running turn.
    ///
    /// # Returns
    ///
    /// The actions without a terminal key press that are to run now.
    fn send_keys(
        &mut self,
        ctx: &egui::Context,
        focus: Focus,
        keeps_draft: bool,
        esc_stops_turn: bool,
    ) -> Vec<String> {
        let Some(sources) = self.sources.as_ref() else {
            return Vec::new();
        };
        self.keys
            .set_label_selection(crate::label_selection::has_selection(ctx));
        let keys = ctx.input_mut(|input| self.keys.route(input, focus));
        // egui chose where Tab or an arrow moves its focus when the frame
        // began, before the router took the press for the App; with the
        // press gone, its focus move is cancelled too (Tab that accepts a
        // completion stays in the prompt, a key the focused sidebar takes
        // moves no widget focus).
        let moves_focus = ctx.input(|input| input.events.iter().any(is_focus_move));
        if !moves_focus {
            ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
        }
        self.app.esc_stops_turn = esc_stops_turn;
        for key in keys {
            if ctx.viewport_id() != egui::ViewportId::ROOT {
                // The dialogs are in the main window, and get their keys there.
                if dialogs::is_in_front(ctx, &self.app) {
                    break;
                }
                // So is the menu of the prompt, which Esc would close.
                let has_menu = self.app.slash_menu.is_some() || self.app.file_menu.is_some();
                if has_menu && key.key == Key::Esc {
                    continue;
                }
            }
            if dialogs::confirm::is_unseen_quit_move(ctx, &self.app, key) {
                continue;
            }
            if !(keeps_draft && self.app.key_edits_prompt(key)) {
                sources.runtime.block_on(self.app.handle_key(key));
            }
        }
        // A modal dialog (or a locked prompt) keeps the keyboard: a keyless
        // action such as the palette must not open over it. Keyed actions
        // went through `App::handle_key`, which applies the same guards.
        let mut actions = self.keys.take_actions();
        if dialogs::active(&self.app).is_some() || self.app.is_input_locked() {
            actions.clear();
        }
        actions.retain(|action| !(keeps_draft && self.app.action_edits_prompt(action)));
        actions
    }

    /// Run the catalog action `id` that has no terminal key press: through
    /// `App::run_action` when app-core knows it, else here.
    fn run_action(&mut self, ctx: &egui::Context, id: &str) {
        let Some(sources) = self.sources.as_ref() else {
            return;
        };
        if sources.runtime.block_on(self.app.run_action(id)) {
            ctx.request_repaint();
            return;
        }
        match id {
            "view.transcript" => self.go_to_tab(ctx, PaneId::Messages),
            "view.workflow" => self.go_to_tab(ctx, PaneId::Workflow),
            "window.workflow" => self.tear_off(ctx, own_window(PaneId::Workflow)),
            "window.diff" => self.tear_off(ctx, own_window(PaneId::Diff)),
            "window.context" => self.tear_off(ctx, own_window(PaneId::Context)),
            "window.autofix" => self.tear_off(ctx, own_window(PaneId::Autofix)),
            "window.log" => self.tear_off(ctx, own_window(PaneId::Log)),
            "window.tasks" => self.tear_off(ctx, own_window(PaneId::Tasks)),
            "window.memory" => self.tear_off(ctx, own_window(PaneId::Memory)),
            "window.bring_back" => self.bring_all_back(ctx),
            "prompt.editor" => self.external_edit.start(ctx, &mut self.app),
            _ => tracing::debug!(action = id, "no handler for the action"),
        }
    }

    /// Run the key presses the dialogs' buttons sent this frame through
    /// `App::handle_key`, as typed keys, and repaint to show the result.
    /// Without attached sources there is no runtime, so they are dropped.
    fn run_dialog_keys(&mut self, ctx: &egui::Context) {
        let keys = dialogs::take_keys(ctx);
        let requests = dialogs::take_requests(ctx);
        let Some(sources) = self.sources.as_ref() else {
            return;
        };
        if keys.is_empty() && requests.is_empty() {
            return;
        }
        // A dialog sends Esc to close itself, never to stop the turn.
        self.app.esc_stops_turn = false;
        for key in keys {
            sources.runtime.block_on(self.app.handle_key(key));
        }
        // A request names an App method, so it runs with the data it was given
        // rather than as command text.
        for request in requests {
            match request {
                dialogs::DialogRequest::UninstallConnector(id) => {
                    sources
                        .runtime
                        .block_on(self.app.connector_catalogue_uninstall(&id));
                }
            }
        }
        ctx.request_repaint();
    }

    /// Run what the answered file dialogs ask for (`files::apply_answer`):
    /// stage the chosen images, or run `/project add` / `/session new` with
    /// the chosen folder. The dialogs wake the window through `ctx` when
    /// they answer. Without attached sources there is no runtime, so the
    /// answers wait.
    fn apply_file_answers(&mut self, ctx: &egui::Context) {
        self.files.bind(ctx);
        // A panel asked for a dialog while drawing (the prompt's `+` menu), so
        // it is queued here, where the window's dialogs live.
        for intent in files::take_requested(ctx) {
            let start = &self.app.cwd_path;
            let start = (!start.as_os_str().is_empty()).then_some(start.as_path());
            self.files.ask(intent, start);
        }
        let Some(sources) = self.sources.as_ref() else {
            return;
        };
        let answers = self.files.take_answers();
        if answers.is_empty() {
            return;
        }
        for (intent, answer) in answers {
            sources
                .runtime
                .block_on(files::apply_answer(ctx, &mut self.app, intent, answer));
        }
        ctx.request_repaint();
    }

    /// Move pending agent events and log records into the [`App`].
    fn drain_sources(&mut self, ctx: &egui::Context) {
        let Some(sources) = self.sources.as_mut() else {
            return;
        };
        let mut drained = 0usize;
        while drained < LOG_DRAIN_LIMIT {
            let Ok(event) = sources.events.try_recv() else {
                break;
            };
            sources.runtime.block_on(self.app.handle_event(event));
            drained += 1;
        }
        if drained == LOG_DRAIN_LIMIT {
            // More may be queued; keep painting so the rest are handled on the
            // next frames instead of stalling this one.
            ctx.request_repaint();
        }
        for record in sources.logs.try_iter().take(LOG_DRAIN_LIMIT) {
            if record.message.is_empty() {
                continue;
            }
            let level = match record.level {
                tracing::Level::ERROR => LogLevel::Error,
                tracing::Level::WARN => LogLevel::Warn,
                _ => LogLevel::Info,
            };
            // Redact before display, as the terminal frontend does.
            let message = codemason_types::sanitize::redact_secrets(&record.message);
            self.app.push_log(level, message, None);
        }
    }
}

/// The request of a command to show `pane` in a window of its own.
const fn own_window(pane: PaneId) -> TearOff {
    TearOff {
        pane,
        pointer: None,
    }
}

/// The toggle chords that turn the left column's panels on and off to match
/// the tab `layout` puts in front of the sessions sidebar's group.
///
/// Returns nothing when the front tab already agrees with the App's flags.
/// Otherwise the panel being left is turned off first: app-core's mutual
/// exclusion is applied by every turn-on, so sending them in the other order
/// would leave the panel the user just left flagged on behind the one they
/// picked. A front of `None` is the sessions sidebar, which has no flag of its
/// own, so showing it only turns the panel off.
fn tab_click_keys(layout: &Layout<PaneId>, app: &App) -> Vec<KeyInput> {
    let front = PaneId::LEFT_TABS
        .into_iter()
        .find(|pane| layout.panel_state(pane) == PanelState::Front);
    let shown = dock::shown_left_tab(app);
    if front == shown {
        return Vec::new();
    }
    // A panel whose flag is already on needs no key; the one that is showing
    // but no longer in front is turned off first.
    let mut keys = Vec::new();
    if let Some(key) = shown
        .filter(|pane| dock::pane_is_flag_set(app, *pane))
        .and_then(dock::panel_command)
        .and_then(command_key)
    {
        keys.push(key);
    }
    if let Some(key) = front
        .filter(|pane| !dock::pane_is_flag_set(app, *pane))
        .and_then(dock::panel_command)
        .and_then(command_key)
    {
        keys.push(key);
    }
    keys
}

/// The key press that runs the keymap command `command`, if it is bound.
///
/// # Arguments
///
/// * `command` - the keymap command id, e.g. `panel.log`.
///
/// # Returns
///
/// `None` when the command is unknown to the keymap.
fn command_key(command: &'static str) -> Option<KeyInput> {
    crate::keys::command_key_input(&craft_keymap::CommandRef::new(command))
}

/// Whether `event` is a press egui moves its keyboard focus on: Tab,
/// Shift+Tab or an arrow key.
fn is_focus_move(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::Key {
            key: egui::Key::Tab
                | egui::Key::ArrowUp
                | egui::Key::ArrowDown
                | egui::Key::ArrowLeft
                | egui::Key::ArrowRight,
            pressed: true,
            ..
        }
    )
}

/// Restyle the dock as Material side sheets (the word-processor layout):
/// panes on `surface_container_low` (the desk), tab strips on
/// `surface_container`, the open tab as a tonal (`secondary_container`)
/// tab, the accent in `primary` and dividers in `outline_variant`.
fn m3_dock_style(style: &mut DockStyle, palette: &Palette) {
    use crate::palette::rgb;

    let m3 = &palette.m3;
    style.background = rgb(m3.surface_container_low);
    style.tab_background = rgb(m3.surface_container);
    style.active_background = rgb(m3.secondary_container);
    style.text = rgb(m3.on_secondary_container);
    style.inactive_text = rgb(m3.on_surface_variant);
    style.accent = rgb(m3.primary);
    style.border = egui::Stroke::new(1.0, rgb(m3.outline_variant));
    style.tab_height = 32.0;
    style.drag_bar_width = crate::dock_tabs::DRAG_BAR_WIDTH;
    style.floating_background = rgb(m3.surface_container_high);
    style.floating_stroke = egui::Stroke::new(1.0, rgb(m3.outline_variant));
}

/// The Messages pane: the transcript, whose right-click opens the context
/// menu.
fn messages_body(ui: &mut egui::Ui, app: &mut App, messages: &mut MessagesView, palette: &Palette) {
    dialogs::context_menu::install(ui.ctx());
    dialogs::context_menu::clear_selection_after_menu(ui.ctx(), app);
    if crate::panels::empty_state::is_empty_session(app) {
        crate::panels::empty_state::empty_state_ui(ui, app, palette);
    }
    // The focused session's pending questions are drawn in the transcript as
    // inline widgets (spec `userquestion` FR-001): the transcript is the one
    // surface for a pending question, so no window-modal dialog draws it.
    //
    // Drawing one is what starts its answer delay, so every pending question is
    // stamped now and gated on its own delay from this frame (FR-018). The
    // stamp is taken before the transcript borrows the list.
    let answerable = app.note_questions_shown();
    let transcript =
        messages.show_with_questions(ui, app, palette, &app.session.questions, &answerable);
    messages.apply_actions(ui.ctx(), app);
    dialogs::context_menu::set_transcript_area(
        ui.ctx(),
        transcript.layer_id,
        transcript.interact_rect,
    );
    // A right-click on the transcript is kept from egui (it would move the
    // text selection) and handed over here.
    let kept_click = dialogs::context_menu::take_transcript_right_click(ui.ctx());
    let right_click = ui.input(|i| i.pointer.button_clicked(egui::PointerButton::Secondary));
    // `contains_pointer`, not `hovered`: the transcript's selectable text
    // sits on top of its hover-only node.
    if (kept_click || (right_click && transcript.contains_pointer())) && !dialogs::locks_prompt(app)
    {
        let message = messages.message_at_pointer().map(str::to_string);
        dialogs::context_menu::open_transcript(ui.ctx(), app, message);
    }
}

/// A pane with no panel of its own (the queue, drawn above the prompt): its
/// name, so the pane is labelled.
fn placeholder(ui: &mut egui::Ui, pane: PaneId) {
    ui.weak(format!("{} panel", pane.label()));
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
