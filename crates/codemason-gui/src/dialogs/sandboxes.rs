//! The Sandboxes dialog (`App::sandbox_panel`): what the hosted execution
//! backends keep on other systems, with buttons to stop and delete it.
//!
//! `/sandboxes` and the **Sandboxes** button of the `/backend` dialog open it.
//! app-core owns the state and every rule: which rows can be ticked, what a row
//! says, and what an action does, which runs in the background and reads the list
//! again. This module only draws [`SandboxPanel`] and calls the App.
//!
//! It is driven with egui's own focus keys (Tab, Shift+Tab, Enter and Space; see
//! [`crate::keys::Focus::Modal`]). `Esc` reaches the App, which withdraws the
//! question before a deletion first and then closes the panel; an open backend
//! menu takes it before that ([`prepare`]). The question stands in place of the
//! list, and the keyboard starts on Cancel there.
//!
//! The question and the list's footer lie at the same place, so what was meant for
//! one could press the other. After such a change the pointer's clicks count only
//! once the buttons have been in view for a while (`Settling`); until then they
//! are dimmed. A held key presses once ([`prepare`]).
//!
//! Dependencies: `codemason-app-core`, `chrono` (ages), `egui` and this crate's
//! Material components.

use chrono::{DateTime, Utc};
use codemason_app_core::app::{
    App, SANDBOX_DELETE_WARNING, SANDBOX_OTHER_PROCESSES, SandboxAction, SandboxLoad, SandboxPanel,
    SandboxPanelRow,
};
use egui::{Align, Id, Layout, RichText, Vec2};

use super::{Headline, material_hint, material_modal_framed};
use crate::material::button::{self, ButtonKind, button, focusable_small_button, link};
use crate::material::checkbox::{checkbox, checkbox_box};
use crate::material::dialog::{dialog_actions, dialog_error};
use crate::material::feedback::{circular_progress, circular_progress_sized, error_banner};
use crate::material::select::select_sized;
use crate::material::strip::paragraph;
use crate::material::table::{
    HEADER_HEIGHT, ROW_HEIGHT, TableColumn, column_widths, noted_table_row, table_header,
    table_row, table_rows,
};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, palette_for, rgb};

/// Title of the dialog.
pub const SANDBOXES_TITLE: &str = "Sandboxes";

/// The accessible name (and hover text) of the close button (Esc).
pub const CLOSE: &str = "Close";

/// The label of the backend select.
pub const BACKEND_LABEL: &str = "Backend";

/// The button that reads the list again.
pub const REFRESH: &str = "Refresh";

/// What is shown while there is no list yet.
pub const LOADING: &str = "Loading sandboxes...";

/// What is shown when the list is empty.
pub const NO_SANDBOXES: &str = "No sandboxes here";

/// What is shown when the list has only hidden rows of other installations.
pub const NONE_OF_OURS: &str = "No sandboxes of this installation here";

/// The line under either, since a new session has none yet.
pub const EMPTY_HINT: &str =
    "A session gets a sandbox when its agent first runs a tool on this backend.";

/// The button that ticks what nobody needs any more.
pub const SELECT_UNUSED: &str = "Select unused";

/// The button that stops the ticked sandboxes.
pub const STOP: &str = "Stop";

/// The button that asks before the ticked sandboxes are deleted.
pub const DELETE_ASK: &str = "Delete...";

/// The button that deletes them.
pub const DELETE: &str = "Delete";

/// The button that withdraws the question.
pub const CANCEL: &str = "Cancel";

/// The button that unfolds messages that are too long for the window.
pub const SHOW_ALL: &str = "Show all";

/// The button that folds them again.
pub const SHOW_LESS: &str = "Show less";

/// The accessible name of the unfolded messages.
pub const MESSAGES: &str = "Messages";

/// The least time for which buttons are in view before a click on them counts, in
/// seconds. It covers a slow double click; egui's own limit is respected as well.
const SETTLE_SECONDS: f64 = 0.5;

/// Opacity of buttons that the pointer cannot press yet.
const SETTLING_OPACITY: f32 = crate::material::DISABLED_CONTENT_OPACITY;

/// How far an arrow key scrolls the unfolded messages, in points.
const SCROLL_LINE: f32 = 20.0;

/// Width of the dialog's content, in points.
const WIDTH: f32 = 760.0;

/// Width of the question's content, in points.
const QUESTION_WIDTH: f32 = 520.0;

/// Width of the backend select, in points.
const SELECT_WIDTH: f32 = 200.0;

/// Size of the progress ring beside the footer's text, in points.
const RING_SIZE: f32 = 20.0;

/// The columns. Their floors fit the smallest window.
const COLUMNS: [TableColumn<'static>; 6] = [
    column("", 0.0, 40.0),
    column("Session", 4.0, 140.0),
    column("State", 2.0, 92.0),
    column("Use", 1.0, 108.0),
    column("Age", 0.5, 48.0),
    column("Workspace", 0.5, 72.0),
];

const fn column(label: &'static str, share: f32, min_width: f32) -> TableColumn<'static> {
    TableColumn {
        label,
        share,
        min_width,
        sortable: false,
    }
}

/// What a control asked for; done after the dialog was drawn.
enum Act {
    Close,
    Refresh,
    ShowBackend(usize),
    /// Tick or untick the sandbox of this name.
    Select(String, bool),
    ShowOthers(bool),
    SelectUnused,
    Stop,
    AskDelete,
    Delete,
    Cancel,
    /// Open the session of the sandbox of this name.
    Open(String),
}

/// The accessible name of a row's checkbox.
///
/// # Arguments
///
/// * `title` - the row's title.
#[must_use]
pub fn select_label(title: &str) -> String {
    format!("Select {title}")
}

/// The headline of the question before `count` sandboxes are deleted.
#[must_use]
pub fn question_title(count: usize) -> String {
    format!("Delete {}?", sandboxes(count))
}

/// The label of the checkbox that shows the `count` rows of other installations.
#[must_use]
pub fn others_label(count: usize) -> String {
    format!("Show other installations ({count})")
}

/// The headline of the banner that names what the user may not do there.
#[must_use]
pub fn permissions_text(missing: &[String]) -> String {
    format!("Missing permissions: {}", missing.join(", "))
}

fn sandboxes(count: usize) -> String {
    let unit = if count == 1 { "sandbox" } else { "sandboxes" };
    format!("{count} {unit}")
}

/// The id of the backend select; its menu is `with("menu")`.
fn select_id() -> Id {
    Id::unique("codemason_sandboxes_backend")
}

/// The egui memory slot of [`Settling`].
fn settling_id() -> Id {
    Id::unique("codemason_sandboxes_settling")
}

/// The id of the unfolded messages, and the egui memory slot of [`Scroll`].
fn messages_id() -> Id {
    Id::unique("codemason_sandboxes_messages")
}

/// The egui memory slot of [`Fold`].
fn fold_id() -> Id {
    Id::unique("codemason_sandboxes_fold")
}

/// Whether the buttons in view have been there long enough for the pointer.
///
/// The question comes up under a pointer that has just clicked, and so does the
/// footer when the question goes. A press counts only when the last frame before it
/// showed the buttons as ready, which takes [`SETTLE_SECONDS`] in view without a
/// click. A click that comes too soon starts that time again, so none of a series
/// gets through. Being shown as ready also means that a window which stood
/// still does not count that time as time to read.
#[derive(Clone, Copy)]
struct Settling {
    /// Whether this is about the question, or else about the list.
    asked: bool,
    /// The last frame that drew it.
    frame: u64,
    /// Since when it is in view without a click, in egui's time.
    since: f64,
    /// Whether it is shown as ready.
    ready: bool,
    /// Whether the last press found it ready.
    pressed_ready: bool,
}

/// How one of the two views came up.
enum Shown {
    /// It was there in the last frame.
    Still,
    /// It is new.
    New,
    /// It is the list, right after the question.
    AfterQuestion,
}

impl Settling {
    /// The state of this frame, which shows the question if `asked`.
    fn update(ctx: &egui::Context, asked: bool) -> (Self, Shown) {
        let (now, pressed, released) =
            ctx.input(|i| (i.time, i.pointer.any_pressed(), i.pointer.any_released()));
        let double_click = ctx.options(|o| o.input_options.max_double_click_delay);
        let frame = ctx.cumulative_frame_nr();
        // Another dialog can have been in its place for a while.
        let last = ctx
            .data(|d| d.get_temp::<Self>(settling_id()))
            .filter(|last| frame <= last.frame + 1);
        let (mut state, shown) = match last {
            Some(last) if last.asked == asked => (last, Shown::Still),
            before => {
                let shown = if before.is_some_and(|last| last.asked) {
                    Shown::AfterQuestion
                } else {
                    Shown::New
                };
                let new = Self {
                    asked,
                    frame,
                    since: now,
                    ready: false,
                    pressed_ready: false,
                };
                (new, shown)
            }
        };
        state.frame = frame;
        if pressed {
            state.pressed_ready = state.ready;
        }
        if (pressed || released) && !state.ready {
            // From the release as well: a slow hand holds the button for a while.
            state.since = now;
        }
        if !state.ready {
            let seen = now - state.since;
            state.ready = seen >= SETTLE_SECONDS && seen > double_click;
            let left = (SETTLE_SECONDS.max(double_click) - seen).max(0.0);
            ctx.request_repaint_after_secs(left as f32);
        }
        ctx.data_mut(|d| d.insert_temp(settling_id(), state));
        (state, shown)
    }

    /// `act`, unless a click asked for it that came too soon. Keys and assistive
    /// technology name the button they press, so they always count.
    fn counted(self, ctx: &egui::Context, act: Option<Act>) -> Option<Act> {
        act.filter(|_| self.pressed_ready || !ctx.input(|i| i.pointer.any_click()))
    }

    /// Whether the pointer has just pressed something too soon.
    fn refused(self, ctx: &egui::Context) -> bool {
        !self.pressed_ready && ctx.input(|i| i.pointer.any_pressed() || i.pointer.any_click())
    }

    /// Dims what is drawn next in `ui` while the pointer cannot press it.
    fn dim(self, ui: &mut egui::Ui) {
        if !self.ready {
            ui.multiply_opacity(SETTLING_OPACITY);
        }
    }
}

/// Take the repeats of a held Enter or Space, which would press whatever has the
/// keyboard by then.
///
/// # Arguments
///
/// * `ctx` - the frame's context, before the router reads input.
pub(super) fn drop_repeats(ctx: &egui::Context) {
    ctx.input_mut(|input| {
        input.events.retain(|event| {
            !matches!(
                event,
                egui::Event::Key {
                    key: egui::Key::Enter | egui::Key::Space,
                    pressed: true,
                    repeat: true,
                    ..
                }
            )
        });
    });
}

/// Take the keys that must not reach egui's focus or the App: `Esc` while the
/// backend menu is open, which the App would close the panel with; the repeats of
/// a held Enter or Space, which would press whatever has the keyboard by then, such
/// as Delete; and those that scroll the unfolded messages.
///
/// # Arguments
///
/// * `ctx` - the frame's context, before the router reads input.
pub fn prepare(ctx: &egui::Context) {
    drop_repeats(ctx);
    if ctx.memory(|memory| memory.has_focus(messages_id())) {
        scroll_keys(ctx);
    }
    let menu = select_id().with("menu");
    if egui::Popup::is_id_open(ctx, menu)
        && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        egui::Popup::close_id(ctx, menu);
    }
}

/// Draw the Sandboxes panel (`App::sandbox_panel`), or the question before a
/// deletion while it is asked.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose panel is drawn, and that the controls act on.
///
/// # Returns
///
/// `true` while the panel is open.
pub fn show(ctx: &egui::Context, app: &mut App) -> bool {
    let Some(panel) = app.sandbox_panel.as_deref() else {
        return false;
    };
    let palette = palette_for(app, ctx);
    let (settling, shown) = Settling::update(ctx, panel.confirm_delete);
    let act = if panel.confirm_delete {
        question(ctx, &palette, panel, settling, &shown)
    } else {
        list(ctx, &palette, panel, settling, &shown)
    };
    if let Some(act) = act {
        run(app, act);
        ctx.request_repaint();
    }
    true
}

fn run(app: &mut App, act: Act) {
    match act {
        Act::Close => app.close_sandbox_panel(),
        Act::Refresh => app.sandbox_refresh(),
        Act::ShowBackend(index) => app.sandbox_show_backend(index),
        Act::Select(name, selected) => app.sandbox_set_selected(&name, selected),
        Act::SelectUnused => app.sandbox_select_unused(),
        Act::Stop => app.sandbox_run(SandboxAction::Stop),
        Act::Delete => app.sandbox_run(SandboxAction::Delete),
        Act::Open(name) => app.sandbox_open_session(&name),
        Act::ShowOthers(show) => {
            if let Some(panel) = app.sandbox_panel.as_mut() {
                panel.show_others = show;
            }
        }
        Act::AskDelete => {
            if let Some(panel) = app.sandbox_panel.as_mut() {
                panel.confirm_delete = true;
            }
        }
        Act::Cancel => {
            if let Some(panel) = app.sandbox_panel.as_mut() {
                panel.confirm_delete = false;
            }
        }
    }
}

/// Draw the question: the sessions, then what a deletion means and the answers,
/// which stay in view while many sessions scroll.
fn question(
    ctx: &egui::Context,
    palette: &Palette,
    panel: &SandboxPanel,
    settling: Settling,
    shown: &Shown,
) -> Option<Act> {
    let labels = panel.selected_labels();
    let mut act = None;
    material_modal_framed(
        ctx,
        palette,
        "codemason_sandboxes_question",
        &question_title(labels.len()),
        QUESTION_WIDTH,
        Headline::Plain,
        &mut act,
        |ui, _| {
            for label in &labels {
                paragraph(ui, label, text_size::BODY, rgb(palette.m3.on_surface));
            }
        },
        |ui, act| {
            ui.add_space(space::LG);
            dialog_error(ui, palette, SANDBOX_DELETE_WARNING);
            material_hint(ui, palette, SANDBOX_OTHER_PROCESSES);
            ui.add_space(space::LG);
            dialog_actions(ui, |ui| {
                settling.dim(ui);
                if button(ui, palette, ButtonKind::Filled, None, DELETE).clicked() {
                    *act = Some(Act::Delete);
                }
                let cancel = button(ui, palette, ButtonKind::Text, None, CANCEL);
                let is_new = match shown {
                    Shown::New | Shown::AfterQuestion => true,
                    Shown::Still => false,
                };
                // An Enter too many must not delete anything. egui takes the focus
                // away for a click elsewhere, also for one that does not count.
                if is_new || settling.refused(ui.ctx()) {
                    cancel.request_focus();
                }
                if cancel.clicked() {
                    *act = Some(Act::Cancel);
                }
            });
        },
    );
    settling.counted(ctx, act)
}

/// Draw the list with its controls. After the question the keyboard goes back to
/// the button that asked it.
fn list(
    ctx: &egui::Context,
    palette: &Palette,
    panel: &SandboxPanel,
    settling: Settling,
    shown: &Shown,
) -> Option<Act> {
    let mut act = None;
    let (_, close) = material_modal_framed(
        ctx,
        palette,
        "codemason_sandboxes_dialog",
        SANDBOXES_TITLE,
        WIDTH,
        Headline::Close(CLOSE),
        &mut act,
        |ui, act| {
            // The select's label stands on its border.
            ui.add_space(space::SM);
            source_row(ui, palette, panel, act);
            ui.add_space(space::SM);
            if !messages(ui, palette, panel) {
                content(ui, palette, panel, act);
            }
        },
        |ui, act| {
            let mut wanted = None;
            footer(ui, palette, panel, settling, shown, &mut wanted);
            if let Some(wanted) = settling.counted(ui.ctx(), wanted) {
                *act = Some(wanted);
            }
        },
    );
    if close { Some(Act::Close) } else { act }
}

/// The backend select, where that backend is, and Refresh.
fn source_row(ui: &mut egui::Ui, palette: &Palette, panel: &SandboxPanel, act: &mut Option<Act>) {
    let size = Vec2::new(ui.available_width(), crate::material::text_field::HEIGHT);
    let layout = Layout::left_to_right(Align::Center);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        ui.spacing_mut().item_spacing.x = space::MD;
        if !panel.backends.is_empty() {
            let ids: Vec<&str> = panel.backends.iter().map(String::as_str).collect();
            let mut index = panel.backend;
            ui.add_enabled_ui(panel.working.is_none(), |ui| {
                let id = select_id();
                let width = SELECT_WIDTH;
                select_sized(ui, palette, id, BACKEND_LABEL, width, &ids, &mut index);
            });
            if index != panel.backend {
                *act = Some(Act::ShowBackend(index));
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let refresh = ui.add_enabled_ui(!is_busy(panel), |ui| {
                button(ui, palette, ButtonKind::Text, None, REFRESH)
            });
            if refresh.inner.clicked() {
                *act = Some(Act::Refresh);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                cell_text(ui, &panel.target, rgb(palette.m3.on_surface_variant));
            });
        });
    });
}

/// A text above the table: how the last action ended, or what is known to be wrong.
#[derive(Debug, Hash)]
struct Message {
    text: String,
    is_problem: bool,
}

/// Whether the messages are folded, because all of them would leave no room for a
/// row.
#[derive(Clone, Copy)]
struct Fold {
    /// Which messages this is about, at which width.
    key: u64,
    /// The height of all of them, in points.
    height: f32,
    /// Whether the user has unfolded them.
    open: bool,
}

/// How far the unfolded messages are scrolled, in points.
#[derive(Clone, Copy, Default)]
struct Scroll {
    offset: f32,
    /// The offset that shows the end.
    end: f32,
    /// The height in view.
    page: f32,
    /// Where a key wants to go.
    wanted: Option<f32>,
}

/// Draw the messages: all of them where a row still fits below, and else one line
/// with a button that shows all of them in place of the table.
///
/// # Returns
///
/// Whether they stand in place of the table.
fn messages(ui: &mut egui::Ui, palette: &Palette, panel: &SandboxPanel) -> bool {
    let missing = &panel.missing_permissions;
    let failed = match &panel.load {
        SandboxLoad::Failed(reason) => Some(reason.clone()),
        SandboxLoad::Loading | SandboxLoad::Ready => None,
    };
    let problems = [
        (!missing.is_empty()).then(|| permissions_text(missing)),
        panel.unreadable_text(),
        failed,
    ];
    let notice = panel.notice.clone().map(|text| (text, false));
    let problems = problems.into_iter().flatten().map(|text| (text, true));
    let all: Vec<Message> = notice
        .into_iter()
        .chain(problems)
        .map(|(text, is_problem)| Message { text, is_problem })
        .collect();
    if all.is_empty() {
        return false;
    }
    let below = if panel.visible_rows().next().is_some() {
        HEADER_HEIGHT + ROW_HEIGHT
    } else {
        0.0
    };
    let room = ui.available_height() - below;
    let key = Id::unique((&all, ui.available_width().to_bits())).value();
    let known = ui
        .data(|d| d.get_temp::<Fold>(fold_id()))
        .filter(|fold| fold.key == key);
    let Some(mut fold) = known.filter(|fold| fold.height > room) else {
        let top = ui.cursor().top();
        all_messages(ui, palette, &all);
        let height = ui.cursor().top() - top;
        let open = false;
        ui.data_mut(|d| d.insert_temp(fold_id(), Fold { key, height, open }));
        if height > room {
            ui.ctx().request_discard("the messages must be folded");
        }
        return false;
    };
    let line = Vec2::new(ui.available_width(), button::SMALL_HEIGHT);
    ui.allocate_ui_with_layout(line, Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = space::SM;
        let label = if fold.open { SHOW_LESS } else { SHOW_ALL };
        if focusable_small_button(ui, palette, label, None).clicked() {
            fold.open = !fold.open;
            ui.data_mut(|d| {
                d.insert_temp(fold_id(), fold);
                d.remove::<Scroll>(messages_id());
            });
            ui.ctx().request_repaint();
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            if fold.open {
                material_hint(ui, palette, "Up/Down scroll");
                return;
            }
            let texts: Vec<&str> = all.iter().map(|one| one.text.as_str()).collect();
            let colour = if all.iter().any(|one| one.is_problem) {
                palette.m3.error
            } else {
                palette.m3.on_surface
            };
            cell_text(ui, &texts.join("  "), rgb(colour));
        });
    });
    if fold.open {
        unfolded(ui, palette, &all);
    }
    fold.open
}

fn all_messages(ui: &mut egui::Ui, palette: &Palette, all: &[Message]) {
    for message in all {
        if message.is_problem {
            error_banner(ui, palette, &message.text, |_| {});
            ui.add_space(space::SM);
        } else {
            let colour = rgb(palette.m3.on_surface);
            paragraph(ui, &message.text, text_size::BODY, colour);
            // The table's header has room of its own.
            ui.add_space(space::XS);
        }
    }
}

/// Draw all messages in the room that is left. They take the keyboard, so that they
/// can be scrolled without a pointer.
fn unfolded(ui: &mut egui::Ui, palette: &Palette, all: &[Message]) {
    let id = messages_id();
    let last = ui.data(|d| d.get_temp::<Scroll>(id)).unwrap_or_default();
    // Room for the focus ring, which is drawn around the text.
    ui.add_space(space::XS);
    let mut area = egui::ScrollArea::vertical()
        .id_salt("codemason_sandboxes_unfolded")
        .max_height(ui.available_height() - space::XS);
    if let Some(wanted) = last.wanted {
        area = area.vertical_scroll_offset(wanted);
    }
    let output = area.show(ui, |ui| all_messages(ui, palette, all));
    // The footer follows the end of a text that is shorter than its room.
    let mut view = output.inner_rect;
    view.set_height(view.height().min(output.content_size.y));
    let scroll = Scroll {
        offset: output.state.clamped_offset().y,
        end: (output.content_size.y - view.height()).max(0.0),
        page: view.height(),
        wanted: None,
    };
    ui.data_mut(|d| d.insert_temp(id, scroll));
    let response = ui.interact(view, id, egui::Sense::focusable_noninteractive());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ScrollView, true, MESSAGES));
    if response.has_focus() {
        let filter = egui::EventFilter {
            vertical_arrows: true,
            ..egui::EventFilter::default()
        };
        ui.memory_mut(|memory| memory.set_focus_lock_filter(id, filter));
    }
    let corners = egui::CornerRadius::same(crate::metrics::radius::XS);
    crate::material::paint_focus_ring(ui, &response, corners, palette);
}

/// Take the keys that scroll the unfolded messages, which have the keyboard.
fn scroll_keys(ctx: &egui::Context) {
    let Some(mut scroll) = ctx.data(|d| d.get_temp::<Scroll>(messages_id())) else {
        return;
    };
    let keys = [
        (egui::Key::ArrowUp, scroll.offset - SCROLL_LINE),
        (egui::Key::ArrowDown, scroll.offset + SCROLL_LINE),
        (egui::Key::PageUp, scroll.offset - scroll.page),
        (egui::Key::PageDown, scroll.offset + scroll.page),
        (egui::Key::Home, 0.0),
        (egui::Key::End, scroll.end),
    ];
    for (key, wanted) in keys {
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key)) {
            scroll.wanted = Some(wanted.clamp(0.0, scroll.end));
            ctx.data_mut(|d| d.insert_temp(messages_id(), scroll));
        }
    }
}

/// The table, or what stands in its place.
fn content(ui: &mut egui::Ui, palette: &Palette, panel: &SandboxPanel, act: &mut Option<Act>) {
    let rows: Vec<&SandboxPanelRow> = panel.visible_rows().collect();
    if !rows.is_empty() {
        table(ui, palette, panel, &rows, act);
        return;
    }
    match panel.load {
        SandboxLoad::Loading => {
            ui.vertical_centered(|ui| {
                circular_progress(ui, palette, LOADING);
                ui.add_space(space::SM);
                material_hint(ui, palette, LOADING);
            });
        }
        // Those that cannot be read are there.
        SandboxLoad::Ready if panel.unreadable.is_empty() => {
            ui.vertical_centered(|ui| {
                let colour = rgb(palette.m3.on_surface_variant);
                let text = if panel.others() > 0 {
                    NONE_OF_OURS
                } else {
                    NO_SANDBOXES
                };
                paragraph(ui, text, text_size::BODY, colour);
                ui.add_space(space::XS);
                material_hint(ui, palette, EMPTY_HINT);
            });
        }
        SandboxLoad::Ready | SandboxLoad::Failed(_) => {}
    }
}

fn table(
    ui: &mut egui::Ui,
    palette: &Palette,
    panel: &SandboxPanel,
    rows: &[&SandboxPanelRow],
    act: &mut Option<Act>,
) {
    let now = Utc::now();
    let widths = column_widths(&COLUMNS, ui.available_width());
    // The messages leave this much; in a still shorter window the whole body scrolls.
    let height = (ui.available_height() - HEADER_HEIGHT).max(ROW_HEIGHT);
    egui::ScrollArea::horizontal()
        .id_salt("codemason_sandboxes_columns")
        .show(ui, |ui| {
            table_header(ui, palette, &COLUMNS, &widths, None);
            let id = "codemason_sandboxes_rows";
            table_rows(ui, id, height, rows.len(), |ui, index| {
                if let Some(row) = rows.get(index) {
                    // By name, so that the keyboard stays on its row in a new list.
                    ui.push_id(&row.row.sandbox.name, |ui| {
                        table_line(ui, palette, panel, row, &widths, height, now, act);
                    });
                }
            });
        });
}

/// Draw one row of a table that shows rows in `height` points.
#[allow(clippy::too_many_arguments)]
fn table_line(
    ui: &mut egui::Ui,
    palette: &Palette,
    panel: &SandboxPanel,
    row: &SandboxPanelRow,
    widths: &[f32],
    height: f32,
    now: DateTime<Utc>,
    act: &mut Option<Act>,
) {
    let name = &row.row.sandbox.name;
    let selected = panel.selected.contains(name);
    let plain = rgb(palette.m3.on_surface);
    let cell = |ui: &mut egui::Ui, column: usize| match column {
        0 if row.is_other() => {}
        0 => {
            // One that came into use since can still be unticked.
            let enabled = panel.working.is_none() && (selected || row.blocked().is_none());
            let label = select_label(&row.title);
            let tick = ui
                .add_enabled_ui(enabled, |ui| checkbox_box(ui, palette, selected, &label))
                .inner;
            keep_neighbours(ui, &tick, height);
            if tick.clicked() {
                *act = Some(Act::Select(name.clone(), !selected));
            }
        }
        1 if row.is_open() => {
            let title = link(ui, palette, &row.title);
            keep_neighbours(ui, &title, height);
            if title.clicked() {
                *act = Some(Act::Open(name.clone()));
            }
        }
        1 => cell_text(ui, &row.title, plain),
        2 => cell_text(ui, &row.state_text(), plain),
        3 => cell_text(ui, row.use_text(), plain),
        4 => cell_text(ui, &row.age_text(now), plain),
        _ => cell_text(ui, &row.workspace_text(), plain),
    };
    match row.note(now) {
        Some(note) => noted_table_row(ui, palette, widths, selected, &note, cell),
        None => table_row(ui, palette, widths, selected, cell),
    };
}

/// Scrolls the rows above and below the cell `ui` into view when its control
/// `response` got the keyboard. Only rows in view are laid out, so Tab would not
/// find the next one otherwise. `height` is the height of the rows in view.
fn keep_neighbours(ui: &egui::Ui, response: &egui::Response, height: f32) {
    if !response.gained_focus() {
        return;
    }
    let row = egui::Rect::from_min_size(ui.max_rect().min, Vec2::new(1.0, ROW_HEIGHT));
    let (wanted, align) = if height < 3.0 * ROW_HEIGHT {
        // Not all three fit. The edge of the one above is enough for it to be laid
        // out, and the one below always is.
        (row.translate(Vec2::new(0.0, -space::XS)), Some(Align::TOP))
    } else {
        (row.expand2(Vec2::new(0.0, ROW_HEIGHT)), None)
    };
    ui.scroll_to_rect_animation(wanted, align, egui::style::ScrollAnimation::none());
}

/// `text` on one line, cut at the cell's edge with the whole of it on hover.
fn cell_text(ui: &mut egui::Ui, text: &str, colour: egui::Color32) {
    let text = RichText::new(text).size(text_size::BODY).color(colour);
    ui.add(egui::Label::new(text).truncate());
}

fn footer(
    ui: &mut egui::Ui,
    palette: &Palette,
    panel: &SandboxPanel,
    settling: Settling,
    shown: &Shown,
    act: &mut Option<Act>,
) {
    let opacity = ui.opacity();
    settling.dim(ui);
    let others = panel.others();
    if others > 0 {
        let label = others_label(others);
        if checkbox(ui, palette, panel.show_others, &label).clicked() {
            *act = Some(Act::ShowOthers(!panel.show_others));
        }
    }
    let count = panel.selected.len();
    let idle = !is_busy(panel);
    ui.add_space(space::SM);
    dialog_actions(ui, |ui| {
        let mut action = |enabled: bool, kind: ButtonKind, label: &str, wanted: Act| {
            let response = ui
                .add_enabled_ui(enabled, |ui| button(ui, palette, kind, None, label))
                .inner;
            if response.clicked() {
                *act = Some(wanted);
            }
            response
        };
        let some = idle && count > 0;
        let delete = action(some, ButtonKind::Tonal, DELETE_ASK, Act::AskDelete);
        match shown {
            Shown::AfterQuestion if some => delete.request_focus(),
            Shown::AfterQuestion | Shown::New | Shown::Still => {}
        }
        action(some, ButtonKind::Outlined, STOP, Act::Stop);
        action(
            idle && panel.has_unused(),
            ButtonKind::Text,
            SELECT_UNUSED,
            Act::SelectUnused,
        );
        // What it says is true at once.
        ui.set_opacity(opacity);
        let room = Vec2::new(ui.available_width(), button::HEIGHT);
        ui.allocate_ui_with_layout(room, Layout::left_to_right(Align::Center), |ui| {
            let text = status_text(panel);
            // An empty list has a ring of its own.
            if !idle && !panel.rows.is_empty() {
                circular_progress_sized(ui, palette, RING_SIZE, &text);
            }
            cell_text(ui, &text, rgb(palette.m3.on_surface_variant));
        });
    });
}

/// What the footer says: what is being done to the rows, or how many are ticked.
fn status_text(panel: &SandboxPanel) -> String {
    let count = panel.selected.len();
    match (panel.working, &panel.load) {
        (Some(SandboxAction::Stop), _) => format!("Stopping {}...", sandboxes(count)),
        (Some(SandboxAction::Delete), _) => format!("Deleting {}...", sandboxes(count)),
        (None, SandboxLoad::Loading) if !panel.rows.is_empty() => "Loading...".to_string(),
        (None, SandboxLoad::Loading | SandboxLoad::Ready | SandboxLoad::Failed(_)) => {
            format!("{count} selected")
        }
    }
}

/// Whether the list is being read or an action runs.
fn is_busy(panel: &SandboxPanel) -> bool {
    panel.working.is_some() || panel.load == SandboxLoad::Loading
}
