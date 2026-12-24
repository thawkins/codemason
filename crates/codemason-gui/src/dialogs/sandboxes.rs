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
//! Dependencies: `codemason-app-core`, `chrono` (ages), `egui` and this crate's
//! Material components.

use chrono::{DateTime, Utc};
use codemason_app_core::app::{
    App, SANDBOX_DELETE_WARNING, SANDBOX_OTHER_PROCESSES, SandboxAction, SandboxLoad, SandboxPanel,
    SandboxPanelRow,
};
use egui::{Align, Id, Layout, RichText, Vec2};

use super::{material_hint, material_modal_framed};
use crate::material::button::{self, ButtonKind, button, link};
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

/// The egui memory slot of whether the question was drawn in the last frame.
fn asked_id() -> Id {
    Id::unique("codemason_sandboxes_asked")
}

/// Let an open backend menu take `Esc`, before the key router gives it to the App
/// and the App closes the panel.
///
/// # Arguments
///
/// * `ctx` - the frame's context, before the router reads input.
pub fn prepare(ctx: &egui::Context) {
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
    let was_asked = ctx.data(|d| d.get_temp::<bool>(asked_id()).unwrap_or(false));
    ctx.data_mut(|d| d.insert_temp(asked_id(), panel.confirm_delete));
    let act = if panel.confirm_delete {
        question(ctx, &palette, panel, !was_asked)
    } else {
        list(ctx, &palette, panel, was_asked)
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
    first_frame: bool,
) -> Option<Act> {
    let labels = panel.selected_labels();
    let mut act = None;
    material_modal_framed(
        ctx,
        palette,
        "codemason_sandboxes_question",
        &question_title(labels.len()),
        QUESTION_WIDTH,
        None,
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
                if button(ui, palette, ButtonKind::Filled, None, DELETE).clicked() {
                    *act = Some(Act::Delete);
                }
                let cancel = button(ui, palette, ButtonKind::Text, None, CANCEL);
                if first_frame {
                    // An Enter too many must not delete anything.
                    cancel.request_focus();
                }
                if cancel.clicked() {
                    *act = Some(Act::Cancel);
                }
            });
        },
    );
    act
}

/// Draw the list with its controls. After the question (`was_asked`) the keyboard
/// goes back to the button that asked it.
fn list(
    ctx: &egui::Context,
    palette: &Palette,
    panel: &SandboxPanel,
    was_asked: bool,
) -> Option<Act> {
    let mut act = None;
    let (_, close) = material_modal_framed(
        ctx,
        palette,
        "codemason_sandboxes_dialog",
        SANDBOXES_TITLE,
        WIDTH,
        Some(CLOSE),
        &mut act,
        |ui, act| {
            // The select's label stands on its border.
            ui.add_space(space::SM);
            source_row(ui, palette, panel, act);
            ui.add_space(space::SM);
            messages(ui, palette, panel);
            content(ui, palette, panel, act);
        },
        |ui, act| footer(ui, palette, panel, was_asked, act),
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

/// How the last action ended, and what is known to be wrong there.
fn messages(ui: &mut egui::Ui, palette: &Palette, panel: &SandboxPanel) {
    if let Some(notice) = &panel.notice {
        paragraph(ui, notice, text_size::BODY, rgb(palette.m3.on_surface));
        ui.add_space(space::MD);
    }
    let missing = &panel.missing_permissions;
    let missing = (!missing.is_empty()).then(|| permissions_text(missing));
    let failed = match &panel.load {
        SandboxLoad::Failed(reason) => Some(reason.clone()),
        SandboxLoad::Loading | SandboxLoad::Ready => None,
    };
    for text in [missing, panel.unreadable_text(), failed]
        .into_iter()
        .flatten()
    {
        error_banner(ui, palette, &text, |_| {});
        ui.add_space(space::MD);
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
                paragraph(ui, NO_SANDBOXES, text_size::BODY, colour);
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
    // Where the messages leave less than two rows, the whole body scrolls.
    let height = (ui.available_height() - HEADER_HEIGHT - space::SM).max(2.0 * ROW_HEIGHT);
    egui::ScrollArea::horizontal()
        .id_salt("codemason_sandboxes_columns")
        .show(ui, |ui| {
            table_header(ui, palette, &COLUMNS, &widths, None);
            let id = "codemason_sandboxes_rows";
            table_rows(ui, id, height, rows.len(), |ui, index| {
                if let Some(row) = rows.get(index) {
                    // By name, so that the keyboard stays on its row in a new list.
                    ui.push_id(&row.row.sandbox.name, |ui| {
                        table_line(ui, palette, panel, row, &widths, now, act);
                    });
                }
            });
        });
}

fn table_line(
    ui: &mut egui::Ui,
    palette: &Palette,
    panel: &SandboxPanel,
    row: &SandboxPanelRow,
    widths: &[f32],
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
            keep_neighbours(ui, &tick);
            if tick.clicked() {
                *act = Some(Act::Select(name.clone(), !selected));
            }
        }
        1 if row.is_open() => {
            let title = link(ui, palette, &row.title);
            keep_neighbours(ui, &title);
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

/// Scrolls the rows above and below a control that got the keyboard into view.
/// Only rows in view are laid out, so Tab would not find the next one otherwise.
fn keep_neighbours(ui: &egui::Ui, response: &egui::Response) {
    if response.gained_focus() {
        let rows = response.rect.expand2(Vec2::new(0.0, ROW_HEIGHT));
        ui.scroll_to_rect_animation(rows, None, egui::style::ScrollAnimation::none());
    }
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
    was_asked: bool,
    act: &mut Option<Act>,
) {
    let others = panel.others();
    if others > 0 {
        let label = others_label(others);
        if checkbox(ui, palette, panel.show_others, &label).clicked() {
            *act = Some(Act::ShowOthers(!panel.show_others));
        }
    }
    let count = panel.selected.len();
    let idle = !is_busy(panel);
    let unused = panel
        .rows
        .iter()
        .any(|row| row.is_unused() && row.blocked().is_none());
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
        if was_asked && some {
            delete.request_focus();
        }
        action(some, ButtonKind::Outlined, STOP, Act::Stop);
        action(
            idle && unused,
            ButtonKind::Text,
            SELECT_UNUSED,
            Act::SelectUnused,
        );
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
