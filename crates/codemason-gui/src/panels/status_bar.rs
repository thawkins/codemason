//! The status bar along the bottom of the window.
//!
//! One row, kept to what the user needs while working:
//!
//! - the compaction/compression activity, the research chip (phase, web
//!   countdown and live run count; a click shows the run's card), the
//!   provider health dot with `Model:` and the model label, the
//!   thinking level, the agent, and the share of the context window the last
//!   request used;
//! - states that need attention, shown only while they apply: the quota from
//!   80%, a non-default execution backend, the `AUTO` chip with its
//!   countdown, the code-index busy tags, and the `N need you` badge for
//!   background sessions waiting on the user;
//! - a `Details` button whose popup holds the rest: the application name and
//!   version, `Project:`, `Branch:`, the last-prompt tag, the backend, the
//!   quota, and a chip for every service ([`Service`]: GCF, code index, lazy
//!   tool loading, activity log, autopilot, edit log, YOLO).
//!
//! Every service indicator, in the bar and in Details, is a dense Material
//! status chip ([`crate::material::chip::chip_dense`]): a green check while
//! the service is on and a red cross while it is off, and a click asks for a
//! [`UiCommand`] that turns the service on or off, which [`status_bar_ui`]
//! returns for the shell to run through `App::run_ui_command` (never through
//! the slash-command queue).
//!
//! The right end of the bar holds the interface controls, drawn right to
//! left: the [`yolo_toggle_ui`] toggle and then the [`zoom_ui`] interface
//! scale, so YOLO mode can be switched from the bar rather than only from
//! `Alt+Y` or `/yolo`. The zoom factor itself is remembered across restarts
//! through the window geometry (`crate::platform::window`).
//!
//! A run's cost and tokens appear in the run-cost banner
//! (`crate::dialogs::banner`) and the log, not here. The labels are app-core's
//! i18n strings. The row wraps when the window is too narrow for it.
//! Characters the window's fonts cannot draw (the status text's icons) are
//! drawn as ASCII stand-ins ([`drawable`]).
//!
//! The turn's progress line - the spinner and the status text, or `Ready` - is
//! not here: it is drawn at the right end of the ribbon's tab strip
//! ([`status_line_ui`], `crate::ribbon`), where the eye already is.
//!
//! Dependencies: `codemason-app-core` (the App), `codemason-config` (i18n
//! labels and the GCF, activity-log and YOLO switches),
//! `codemason-tools-core` (the edit-log switch), `egui`,
//! [`crate::material`] and [`crate::palette`].

use codemason_app_core::app::{App, UiCommand};
use codemason_app_core::styled::ThemeColor;
use codemason_config::i18n::{MessageKey, t};
use codemason_types::strutil::format_mmss;
use egui::{Color32, RichText, Role, WidgetInfo};

use crate::icons::Icon;
use crate::material::badge::{BadgeTone, badge};
use crate::material::button::small_button;
use crate::material::chip::{ChipKind, chip_dense, chip_dense_capped, chip_dense_width};
use crate::material::feedback::plain_tooltip;
use crate::palette::Palette;
use crate::panels::context::context_used_percent;
use crate::styled_text::drawable;
use crate::window_slot::window_slot;

/// Accessible label of the status bar.
pub const STATUS_BAR_LABEL: &str = "Status bar";

/// Accessible label of the turn's progress line at the right of the ribbon.
pub const STATUS_LINE_LABEL: &str = "Status";

/// Accessible label of the spinner shown while a turn is running.
pub const BUSY_LABEL: &str = "Working";

/// The status line while a quit waits for a save or a start of a workflow.
pub const QUIT_WAITS: &str = "Quitting once the workflows are saved or started";

/// A progress spinner one line of body text high: Material's circular
/// progress indicator at that size, labelled `label` for assistive
/// technology.
pub(crate) fn busy_spinner(ui: &mut egui::Ui, palette: &Palette, label: &str) {
    let size = ui.text_style_height(&egui::TextStyle::Body);
    crate::material::feedback::circular_progress_sized(ui, palette, size, label);
}

/// Characters of the last prompt shown in its tag, as in the TUI.
const PROMPT_TAG_CHARS: usize = 48;

/// The last-prompt tag: the first [`PROMPT_TAG_CHARS`] characters of the
/// prompt, plus `....` when it is longer, in square brackets; empty when
/// there is no prompt (the TUI's `prompt_display_text`).
fn prompt_tag(prompt: &str) -> String {
    if prompt.is_empty() {
        return String::new();
    }
    let mut chars = prompt.chars();
    let mut text: String = chars.by_ref().take(PROMPT_TAG_CHARS).collect();
    if chars.next().is_some() {
        text.push_str("....");
    }
    format!("[{text}]")
}

/// Remaining wall-clock seconds of an autopilot run with a time limit.
fn autopilot_remaining_secs(app: &App) -> Option<u64> {
    if !app.session.autopilot_enabled {
        return None;
    }
    let limit = app.session.autopilot_time_limit_secs?;
    let started = app.session.autopilot_started_at?;
    Some(limit.saturating_sub(started.elapsed().as_secs()))
}

/// `HH:MM:SS` for a number of seconds.
fn format_countdown(total_secs: u64) -> String {
    let hours = total_secs / 3600;
    let minutes = (total_secs % 3600) / 60;
    let seconds = total_secs % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}

/// One status item: a label drawn in `color`.
fn item(ui: &mut egui::Ui, text: impl Into<String>, color: Color32, strong: bool) {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let text = drawable(ui.ctx(), &font, &text.into());
    let mut rich = RichText::new(text).color(color);
    if strong {
        rich = rich.strong();
    }
    ui.label(rich);
}

/// The widest count line [`AutofixPanelView::counts`] can put in the bar's
/// Auto-fix slot, so the slot is measured from text that can really appear.
const AUTOFIX_SLOT_SAMPLE: &str = "Auto-fix: 12 watched, 4 paused";

/// The room the Auto-fix chip is given, whatever it has to say.
///
/// A fixed slot, sized for [`AUTOFIX_SLOT_SAMPLE`]: the line either is the
/// count for the focused session or a wake-up summary, which quotes a forge's
/// own words and can be any length. One that does not fit is cut with an
/// ellipsis, as the ribbon's status line is (`status_line_ui`).
fn autofix_slot_width(ui: &egui::Ui) -> f32 {
    chip_dense_width(
        ui,
        ChipKind::Assist,
        Some(Icon::Autofix),
        AUTOFIX_SLOT_SAMPLE,
    )
}

/// A service the status bar shows as an on/off chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    /// GCF tool-result encoding.
    Gcf,
    /// The code index.
    CodeIndex,
    /// Lazy tool loading (`tools.lazy_load.mode`).
    LazyTools,
    /// The activity log.
    ActivityLog,
    /// Autopilot (autonomous operation).
    Autopilot,
    /// The edit log.
    EditLog,
    /// YOLO mode (tool calls run without asking).
    Yolo,
}

impl Service {
    /// Every service, in the order Details shows them.
    pub const ALL: [Self; 7] = [
        Self::Gcf,
        Self::CodeIndex,
        Self::LazyTools,
        Self::ActivityLog,
        Self::EditLog,
        Self::Autopilot,
        Self::Yolo,
    ];

    /// The chip's text, also its accessible name.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Gcf => "GCF",
            Self::CodeIndex => "CDX",
            Self::LazyTools => "LAZY",
            Self::ActivityLog => "LOG",
            Self::Autopilot => "AUTO",
            Self::EditLog => "EDIT",
            Self::Yolo => "YOLO",
        }
    }

    /// The service's full name, shown when the pointer rests on the chip.
    const fn title(self) -> &'static str {
        match self {
            Self::Gcf => "GCF tool-result encoding",
            Self::CodeIndex => "Code index",
            Self::LazyTools => "Lazy tool loading",
            Self::ActivityLog => "Activity log",
            Self::Autopilot => "Autopilot",
            Self::EditLog => "Edit log",
            Self::Yolo => "YOLO mode",
        }
    }

    /// Whether the service is on.
    pub fn is_on(self, app: &App) -> bool {
        match self {
            Self::Gcf => codemason_config::gcf::is_enabled(),
            Self::CodeIndex => app.code_index_enabled,
            Self::LazyTools => {
                codemason_config::tools_lazy_load::mode() != codemason_config::LazyLoadMode::Off
            }
            Self::ActivityLog => codemason_config::activity_log::is_enabled(),
            Self::Autopilot => app.session.autopilot_enabled,
            Self::EditLog => codemason_tools_core::edit_log::is_edit_log_enabled(),
            Self::Yolo => codemason_config::yolo::is_enabled(),
        }
    }

    /// The UI operation that turns the service on (`on`) or off.
    pub const fn command(self, on: bool) -> UiCommand {
        match self {
            Self::Gcf => UiCommand::Gcf(on),
            Self::CodeIndex => UiCommand::CodeIndex(on),
            Self::LazyTools => UiCommand::LazyTools(on),
            Self::ActivityLog => UiCommand::ActivityLog(on),
            Self::Autopilot => UiCommand::Autopilot(on),
            Self::EditLog => UiCommand::EditLog(on),
            Self::Yolo => UiCommand::Yolo(on),
        }
    }

    /// How the chip's tooltip names the operation it runs, e.g. `/gcf on`.
    pub const fn command_label(self, on: bool) -> &'static str {
        match (self, on) {
            (Self::Gcf, true) => "/gcf on",
            (Self::Gcf, false) => "/gcf off",
            (Self::CodeIndex, true) => "/codeindex on",
            (Self::CodeIndex, false) => "/codeindex off",
            (Self::LazyTools, true) => "/tools lazy on",
            (Self::LazyTools, false) => "/tools lazy off",
            (Self::ActivityLog, true) => "/alog on",
            (Self::ActivityLog, false) => "/alog off",
            (Self::Autopilot, true) => "/autopilot on",
            (Self::Autopilot, false) => "/autopilot off",
            (Self::EditLog, true) => "/editlog on",
            (Self::EditLog, false) => "/editlog off",
            (Self::Yolo, true) => "/yolo on",
            (Self::Yolo, false) => "/yolo off",
        }
    }

    /// The chip kind for the state `on`: the services that let the agent
    /// act without asking are caution chips.
    const fn kind(self, on: bool) -> ChipKind {
        let caution = match self {
            Self::Autopilot | Self::Yolo => true,
            Self::Gcf | Self::CodeIndex | Self::LazyTools | Self::ActivityLog | Self::EditLog => {
                false
            }
        };
        ChipKind::Status { on, caution }
    }
}

/// A service's chip: selected while the service is on. A click returns the
/// slash command that flips it.
fn service_chip(
    ui: &mut egui::Ui,
    app: &App,
    palette: &Palette,
    service: Service,
) -> Option<UiCommand> {
    let on = service.is_on(app);
    let command = service.command(!on);
    let state = if on { "on" } else { "off" };
    let response =
        chip_dense(ui, palette, service.kind(on), None, service.label()).on_hover_text(format!(
            "{}: {state}. Click to run {}",
            service.title(),
            service.command_label(!on)
        ));
    response.clicked().then_some(command)
}

/// The chip of the `DESK` switch with the number of shared windows. It is no
/// [`Service`]: a click opens its dialog, as only that turns `DESK` on. There is none
/// where windows cannot be shared.
fn desk_chip(ui: &mut egui::Ui, app: &App, palette: &Palette) -> Option<UiCommand> {
    if !app.is_desk_supported() {
        return None;
    }
    let on = codemason_config::desk::is_on();
    let count = if on {
        codemason_agent::desk::desk().windows().len()
    } else {
        0
    };
    let label = if count == 0 {
        "DESK".to_string()
    } else {
        format!("DESK {count}")
    };
    let state = if on { "on" } else { "off" };
    let kind = ChipKind::Status { on, caution: true };
    let response = chip_dense(ui, palette, kind, None, &label).on_hover_text(format!(
        "Models can look at windows you share: {state}. Click to open the dialog"
    ));
    response.clicked().then_some(UiCommand::Desk)
}

/// Accessible label of the button that opens the details popup.
pub const DETAILS_LABEL: &str = "Details";

/// The quota percentage from which the quota is shown in the bar itself.
const QUOTA_WARN_PERCENT: u32 = 80;

/// The colour a quota percentage is drawn in.
fn quota_color(percent: u32, palette: &Palette) -> Color32 {
    match percent {
        95.. => palette.error,
        QUOTA_WARN_PERCENT..=94 => palette.warning,
        _ => palette.success,
    }
}

/// The turn's progress line's text, and whether it is the idle `Ready` state. A quit
/// that waits is said instead, as no dialog is open then.
///
/// The status text is passed through [`drawable`], as it is drawn.
fn status_line_text(ui: &egui::Ui, app: &App) -> (String, bool) {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let is_quitting = app.is_quit_waiting();
    let idle = !is_quitting && (app.status.is_empty() || app.status.eq_ignore_ascii_case("Ready"));
    let text = if is_quitting {
        QUIT_WAITS.to_string()
    } else if idle {
        t(MessageKey::StatusReady).trim_end().to_string()
    } else {
        app.status.clone()
    };
    (drawable(ui.ctx(), &font, &text), idle)
}

/// The turn's progress line: a spinner while the focused session's turn is
/// running, then the status text, or `Ready` when it has none.
///
/// It is drawn at the right end of the ribbon's tab strip
/// (`crate::ribbon::tab_strip`), not in the status bar, so the bar carries
/// only the states that describe the window. A line too wide for `ui` is cut
/// with an ellipsis.
///
/// # Arguments
///
/// * `ui` - the ui to draw into, laid out left to right.
/// * `app` - the App whose status is shown.
/// * `palette` - the colours to draw with.
pub fn status_line_ui(ui: &mut egui::Ui, app: &App, palette: &Palette) {
    if app.session.is_processing {
        busy_spinner(ui, palette, BUSY_LABEL);
    }
    let (text, idle) = status_line_text(ui, app);
    let mut rich = RichText::new(text).color(if idle {
        palette.success
    } else {
        palette.warning
    });
    if !idle {
        rich = rich.strong();
    }
    ui.add(egui::Label::new(rich).truncate());
}

/// The status line of the window of a session: its state with the time a turn has
/// run, or what the last command said, and at the right the model and the folder.
///
/// # Arguments
///
/// * `ui` - the ui of the bottom of the window.
/// * `app` - the App, with the session of the window as the current one.
/// * `palette` - the colours to draw with.
pub fn session_status_ui(ui: &mut egui::Ui, app: &App, palette: &Palette) {
    ui.horizontal(|ui| {
        // Half of the line for these two, so that the state can be read.
        let most = ui.available_width() / 4.0;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let model = app.provider_model_label();
            for text in std::iter::once(app.cwd.clone()).chain(model) {
                ui.scope(|ui| {
                    ui.set_max_width(most);
                    let text = RichText::new(text).color(palette.muted);
                    ui.add(egui::Label::new(text).truncate());
                });
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if app.session.is_processing
                    && let Some(start) = app.session.prompt_start_time
                {
                    let time = format_mmss(start.elapsed().as_secs());
                    item(ui, time, palette.muted, false);
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_secs(1));
                }
                status_line_ui(ui, app, palette);
            });
        });
    });
}

/// How wide the turn's progress line needs, at most `max`: the spinner while a
/// turn is running, then the status text.
///
/// The ribbon sizes its slot with this before drawing, so a short line leaves
/// the room to the tabs.
///
/// # Arguments
///
/// * `ui` - the ui whose fonts and spacing are used.
/// * `app` - the App whose status is measured.
/// * `palette` - the colours to measure with.
/// * `max` - the widest the line may be, in points.
pub fn status_line_width(ui: &egui::Ui, app: &App, palette: &Palette, max: f32) -> f32 {
    let (text, idle) = status_line_text(ui, app);
    let font = egui::TextStyle::Body.resolve(ui.style());
    let colour = if idle {
        palette.success
    } else {
        palette.warning
    };
    let text_width = crate::material::text_galley(ui, &text, font, colour)
        .size()
        .x;
    let spinner = if app.session.is_processing {
        ui.text_style_height(&egui::TextStyle::Body) + ui.spacing().item_spacing.x
    } else {
        0.0
    };
    (spinner + text_width).min(max.max(0.0))
}

/// The bar: what the turn is doing, which model and agent it uses, and the
/// states that need attention. Everything else is in [`details`].
///
/// Returns the operation a clicked service chip asks for.
fn summary(ui: &mut egui::Ui, app: &App, palette: &Palette) -> Option<UiCommand> {
    let mut command = None;
    if let Some(line) = app.autofix_status_line() {
        // The Auto-fix state is an assist chip, not a muted string: it says
        // what Auto-fix is doing with the focused session's request, and
        // pressing it shows the pane that carries the same facts in full.
        //
        // The chip is drawn inside a slot of its own, as the plain item it
        // replaced was: the line either is the count for the focused session
        // or a wake-up summary, which quotes a forge's own words and can be
        // any length, and a bar laid out wrapped must not take a second row
        // because of what one of its items happens to say. A short line leaves
        // the rest of its slot empty; a long one is cut with an ellipsis and
        // the hover gives it back whole.
        let slot_width = autofix_slot_width(ui);
        // The slot is taken before the chip is drawn, and the chip is drawn
        // inside it, so the item costs the same whatever the line says. Filling
        // the room left over with space afterwards was a few points short
        // whenever the line was cut - an elided galley stops just inside its
        // ceiling - and a few points is enough to move the item after this one
        // onto a row of its own.
        let (slot, _) = ui.allocate_exact_size(
            egui::vec2(
                (slot_width - ui.spacing().item_spacing.x).max(0.0),
                crate::material::chip::DENSE_HEIGHT,
            ),
            egui::Sense::hover(),
        );
        let mut slot_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(slot)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let chip = chip_dense_capped(
            &mut slot_ui,
            palette,
            ChipKind::Assist,
            Some(Icon::Autofix),
            &line,
            slot.width(),
        );
        if plain_tooltip(chip, palette, &line).clicked() {
            command = Some(UiCommand::AutofixPanel);
        }
    }
    if let Some(research) = research_chip(app, std::time::Instant::now()) {
        // An assist chip (R-39): it says which phase a run is in and how many
        // are going, in any session, and a click takes the reader to the run.
        let chip = chip_dense(ui, palette, ChipKind::Assist, None, &research.label);
        if plain_tooltip(chip, palette, &research.label).clicked() {
            let slot = research_jump_id(ui.ctx());
            ui.ctx().data_mut(|d| d.insert_temp(slot, research.clone()));
        }
        if research.label.contains(':') {
            // The web phase's countdown is in the label: tick it.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(1));
        }
    }
    let (compact, compress) = (
        app.session.compact_in_progress,
        app.session.compress_in_progress,
    );
    if compact || compress {
        let label = match (compact, compress) {
            (true, true) => "cmp+compress",
            (true, false) => "compacting",
            (false, _) => "compressing",
        };
        item(ui, label, palette.warning, true);
    }
    if let Some(label) = app.provider_model_label() {
        let health = match app.provider_health_status() {
            Some(true) => palette.success,
            Some(false) => palette.error,
            None => palette.warning,
        };
        item(ui, "*", health, true);
        item(
            ui,
            format!("{}{label}", t(MessageKey::StatusModel)),
            palette.text,
            true,
        );
    }
    if let Some(level) = app.session.selected_thinking_level {
        item(
            ui,
            format!(
                "{} {}",
                t(MessageKey::StatusThinking).trim(),
                App::thinking_level_short(level)
            ),
            palette.muted,
            false,
        );
    }
    if !app.session.agent_name.is_empty() {
        item(
            ui,
            format!("Agent: {}", app.session.agent_name),
            palette.muted,
            false,
        );
    }
    if let Some(percent) = context_used_percent(app) {
        item(ui, format!("Context: {percent}%"), palette.muted, false);
    }
    if let Some(percent) = app.quota_percent.map(|quota| quota as u32)
        && percent >= QUOTA_WARN_PERCENT
    {
        item(
            ui,
            format!("quota: {percent}%"),
            quota_color(percent, palette),
            true,
        );
    }
    // A non-default backend changes where commands run, so it stays in view.
    if !app.session.active_backend.is_empty() && app.session.active_backend != "local" {
        item(
            ui,
            format!("Backend:{}", app.session.active_backend),
            palette.color(ThemeColor::Info),
            false,
        );
    }
    if app.session.autopilot_enabled {
        command = command.or(service_chip(ui, app, palette, Service::Autopilot));
        if let Some(remaining) = autopilot_remaining_secs(app) {
            item(
                ui,
                format!("[{}]", format_countdown(remaining)),
                palette.muted,
                true,
            );
        }
    }
    if codemason_config::desk::is_on() {
        command = command.or(desk_chip(ui, app, palette));
    }
    if app.code_index_busy {
        item(ui, "BUSY:cdx-idx", palette.warning, true);
    }
    if app.code_index_graph_busy {
        item(ui, "BUSY:cdx-graph", palette.color(ThemeColor::Info), true);
    }
    let waiting = app.background.waiting_count();
    if waiting > 0 {
        // UI-14: the Material badge in the error tone, M3's colour for a
        // count that asks for attention.
        badge(
            ui,
            palette,
            BadgeTone::Error,
            &format!("{waiting} need you"),
        );
    }
    // Click-only (`small_button`): a focusable button would share Enter with
    // the prompt, which sends the draft.
    let response = small_button(ui, palette, DETAILS_LABEL, None);
    // The popup has a fixed id: the AUTO and YOLO chips before the button
    // come and go, and an id taken from the button's would change with them,
    // closing the popup when one of them is flipped from inside it. It stays
    // open on a chip's click, so several services can be flipped in one
    // visit.
    let picked = egui::Popup::menu(&response)
        .id(egui::Id::unique("status_bar_details"))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| details(ui, app, palette));
    let picked = picked.and_then(|inner| inner.inner);
    if matches!(picked, Some(UiCommand::Desk)) {
        // It would stay over the dialog.
        egui::Popup::close_id(ui.ctx(), egui::Id::unique("status_bar_details"));
    }
    command.or(picked)
}

/// The details popup: identity, place, the last prompt, the backend, the
/// quota and a chip for every service.
///
/// Returns the operation a clicked service chip asks for.
fn details(ui: &mut egui::Ui, app: &App, palette: &Palette) -> Option<UiCommand> {
    item(
        ui,
        format!("codemason v{}", env!("CARGO_PKG_VERSION")),
        palette.success,
        true,
    );
    item(
        ui,
        format!("{}{}", t(MessageKey::StatusProject), app.cwd),
        palette.text,
        false,
    );
    if let Some(branch) = &app.git_branch {
        item(
            ui,
            format!("{}{branch}", t(MessageKey::StatusBranch)),
            palette.text,
            false,
        );
    }
    let tag = prompt_tag(&app.session.last_prompt);
    if !tag.is_empty() {
        item(ui, tag, palette.color(ThemeColor::Info), true);
    }
    if !app.session.active_backend.is_empty() {
        item(
            ui,
            format!("Backend:{}", app.session.active_backend),
            palette.color(ThemeColor::Info),
            false,
        );
    }
    if let Some(percent) = app.quota_percent.map(|quota| quota as u32) {
        item(
            ui,
            format!("quota: {percent}%"),
            quota_color(percent, palette),
            true,
        );
    }
    ui.separator();
    // Wrapped, so every chip stays reachable in a narrow or zoomed window.
    ui.horizontal_wrapped(|ui| {
        let picked = Service::ALL.into_iter().fold(None, |picked, service| {
            picked.or(service_chip(ui, app, palette, service))
        });
        picked.or(desk_chip(ui, app, palette))
    })
    .inner
}

/// The status bar's research chip (R-39): what it says, and the run a click
/// goes to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResearchChip {
    /// The chip's text, also its accessible name:
    /// `Research: Web 1:23 - 2 running`.
    pub label: String,
    /// The session that owns the run the click goes to.
    pub session_id: Option<String>,
    /// The run's item name, whose card the transcript scrolls to.
    pub name: String,
    /// Whether the run waits for its list to be checked, which the click opens.
    pub review: bool,
}

/// The research chip for `app`'s live runs, if any is going (R-39).
///
/// It names the phase of the newest live run - with the web phase's time left
/// while that window is open - and how many runs are going in every session.
/// This replaces the `web:1:23` item, which showed only during the web phase
/// and only for the first run.
///
/// A run that reports its stages has the step of its card instead, `Research: 4
/// of 7`, and the number of runs only when there are several. One that waits for
/// the reader, to check its list or answer a question, comes before all others:
/// nothing else on the bar says so once its card is out of view.
///
/// # Arguments
///
/// * `app` - the App whose trackers are read.
/// * `now` - the instant the web countdown is measured from.
///
/// # Returns
///
/// The chip, or `None` while no run is going.
#[must_use]
pub fn research_chip(app: &App, now: std::time::Instant) -> Option<ResearchChip> {
    let live: Vec<_> = app
        .research_progress
        .iter()
        .filter(|run| run.is_running())
        .collect();
    let review = |run: &&&codemason_app_core::research_progress::ResearchProgress| {
        let mut reviews = app.research_reviews.iter();
        reviews.any(|review| review.name == run.name && review.session_id == run.session_id)
    };
    let waiting = live.iter().find(review);
    let checks = waiting.is_some();
    let waiting = waiting.or_else(|| live.iter().find(|run| run.waits_for_answer()));
    let run = waiting.or(live.last())?;
    let step = if checks {
        Some("waiting for your check".to_string())
    } else if run.waits_for_answer() {
        Some("waiting for your answer".to_string())
    } else {
        run.recipe.as_ref().map(|recipe| match recipe.step() {
            Some((number, of, _)) => format!("{number} of {of}"),
            None => "finishing".to_string(),
        })
    };
    if let Some(step) = step {
        let others = match live.len() {
            1 => String::new(),
            count => format!(" - {count} running"),
        };
        return Some(ResearchChip {
            label: format!("Research: {step}{others}"),
            session_id: run.session_id.clone(),
            name: run.name.clone(),
            review: checks,
        });
    }
    let phase = if run.deck.is_some() {
        "deck".to_string()
    } else {
        crate::panels::research_widget::phase_rows(run)
            .into_iter()
            .rfind(|row| row.state == crate::material::stepper::StepState::Current)
            .map_or_else(
                || "starting".to_string(),
                |row| crate::panels::research_widget::phase_title(row.phase).to_string(),
            )
    };
    let clock = run
        .web_phase_deadline
        .map(|deadline| deadline.saturating_duration_since(now).as_secs())
        .filter(|secs| *secs > 0)
        .map(|secs| format!(" {}:{:02}", secs / 60, secs % 60))
        .unwrap_or_default();
    Some(ResearchChip {
        label: format!("Research: {phase}{clock} - {} running", live.len()),
        session_id: run.session_id.clone(),
        name: run.name.clone(),
        review: false,
    })
}

/// The egui memory slot of a research chip click not yet carried out.
fn research_jump_id(ctx: &egui::Context) -> egui::Id {
    window_slot(ctx, egui::Id::unique("status_bar_research_jump"))
}

/// Draw the status bar into `ui`.
///
/// Like the TUI, it refreshes the App's cached model label first, so the
/// label follows a model or provider change.
///
/// # Arguments
///
/// * `ui` - the status bar's panel.
/// * `app` - the App whose status is shown.
/// * `palette` - the colours to draw with.
///
/// # Returns
///
/// The operation a clicked service chip asks for (such as
/// `UiCommand::Yolo(false)`), for the caller to run through
/// `App::run_ui_command`.
pub fn status_bar_ui(ui: &mut egui::Ui, app: &mut App, palette: &Palette) -> Option<UiCommand> {
    app.update_cached_provider_model_label(app.compute_provider_model_label());
    let inner = ui.horizontal_wrapped(|ui| {
        // As tall as a chip whether or not one shows, so the bar keeps its
        // height when YOLO or autopilot turns on or off.
        ui.set_min_height(crate::material::chip::DENSE_HEIGHT);
        summary(ui, app, palette)
    });
    let bar = ui.interact(
        inner.response.rect,
        ui.scope_id().with("status_bar"),
        egui::Sense::hover(),
    );
    bar.widget_info(|| WidgetInfo::labeled(Role::Status, true, STATUS_BAR_LABEL));
    // A research chip click (R-39): focus the session that owns the run, then
    // scroll its transcript to the run's card.
    let slot = research_jump_id(ui.ctx());
    if let Some(jump) = ui.ctx().data_mut(|d| d.remove_temp::<ResearchChip>(slot)) {
        let session = jump.session_id.as_deref();
        match session.map_or(Ok(()), |session| app.switch_to_session(session)) {
            Ok(()) => {
                crate::panels::messages::scroll_to_research(ui.ctx(), &jump.name);
                if jump.review {
                    crate::dialogs::research_review::open(ui.ctx(), &jump.name);
                }
            }
            Err(error) => app.status = codemason_app_core::status_text::session_refused(error),
        }
    }
    inner.inner
}

/// Accessible name of the status bar's zoom slider.
pub const ZOOM_LABEL: &str = "Zoom";

/// The zoom the status bar's slider covers, as egui zoom factors: 10% to 200%.
/// The floor is low enough that the whole window fits on a small screen, and
/// that a picture of it shows the whole of the interface.
pub const ZOOM_RANGE: std::ops::RangeInclusive<f32> = 0.1..=2.0;

/// The status bar's zoom control (the word-processor layout): the zoom as a
/// percentage and a compact Material slider over [`ZOOM_RANGE`] that sets
/// the window's zoom factor (when the pointer is released, or at once from
/// the arrow keys), which Ctrl+Plus and Ctrl+Minus also change.
///
/// # Arguments
///
/// * `ui` - the status bar's ui, laid out right to left.
/// * `palette` - the colours.
pub fn zoom_ui(ui: &mut egui::Ui, palette: &Palette) {
    let ctx = ui.ctx().clone();
    // While the pointer is down the new zoom is only held: applying it would
    // rescale the slider under the pointer, which would move the value again.
    let pending = ui.scope_id().with("zoom_pending");
    let held = ui.data(|d| d.get_temp::<f32>(pending));
    let mut zoom = held.unwrap_or_else(|| ctx.zoom_factor());
    let size = egui::vec2(140.0, ui.spacing().interact_size.y);
    let slider = crate::material::feedback::slider_sized(
        ui, palette, &mut zoom, ZOOM_RANGE, ZOOM_LABEL, size,
    );
    if slider.is_pointer_button_down_on() {
        ui.data_mut(|d| d.insert_temp(pending, zoom));
    } else if slider.changed() || held.is_some() {
        ui.data_mut(|d| d.remove::<f32>(pending));
        // Whole percent steps, so the label and the zoom agree.
        ctx.set_zoom_factor((zoom * 100.0).round() / 100.0);
    }
    ui.label(egui::RichText::new(format!("{:.0}%", zoom * 100.0)).color(palette.muted));
}

/// Accessible name of the status bar's YOLO toggle.
pub const YOLO_LABEL: &str = "YOLO";

/// What YOLO is, in the toggle's hover text.
const YOLO_HINT: &str = "bypasses command validation and tool restrictions";

/// The status bar's YOLO toggle: the dense caution status chip that reads
/// `YOLO`, with a green check while the mode is on and a red cross while it
/// is off. It is always in view, so the summary has no YOLO chip of its own;
/// Details lists YOLO with the other services.
///
/// A click toggles the mode through
/// [`App::toggle_yolo`](codemason_app_core::app::App::toggle_yolo), the same
/// path `Alt+Y` and `/yolo` take, so the chip, the status line, the log and
/// the persisted config value always agree.
///
/// # Arguments
///
/// * `ui` - the status bar's ui, laid out right to left.
/// * `app` - the App whose YOLO state is shown and toggled.
/// * `palette` - the colours.
pub fn yolo_toggle_ui(ui: &mut egui::Ui, app: &mut App, palette: &Palette) {
    let on = codemason_config::yolo::is_enabled();
    let chip = chip_dense(ui, palette, Service::Yolo.kind(on), None, YOLO_LABEL);
    let chip = chip.on_hover_text(format!(
        "{YOLO_HINT} (Alt+Y). Currently {}.",
        if on { "on" } else { "off" }
    ));
    if chip.clicked() {
        app.toggle_yolo();
    }
}
