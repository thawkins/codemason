//! The tooltip of a loop or a spec run on the session map, with every task of a
//! spec.
//!
//! Dependencies: `egui` and the tooltip card of [`crate::material::feedback`].

use codemason_app_core::agent_rows::RowTip;
use codemason_app_core::message_blocks::{SpecTaskRow, SpecTaskState};
use egui::{Align2, FontId, Id, Response, Role, Sense, WidgetInfo, vec2};

use crate::material::feedback::{card_divider, card_surface, rested_for_tooltip};
use crate::material::{elided_galley, one_line};
use crate::metrics::text_size;
use crate::palette::{Palette, rgb};

/// Height of a line of a tooltip's task list, and what the rest of the tooltip
/// and the edges of the window need.
const TASK_ROW: f32 = 18.0;
const TIP_ROOM: f32 = 180.0;

/// Show all there is to say about a run while the pointer rests on its `card`,
/// or while that has the keyboard.
pub(super) fn run_tooltip(
    ui: &egui::Ui,
    palette: &Palette,
    card: &Response,
    tip: &RowTip,
    tasks: &[SpecTaskRow],
) {
    let ctx = ui.ctx();
    let pointer = ctx.pointer_latest_pos().filter(|_| card.hovered());
    let anchor = match pointer {
        Some(at) if rested_for_tooltip(ctx) => at + vec2(12.0, 16.0),
        None if card.has_focus() => {
            let to_window = ctx.layer_transform_to_global(ui.layer_id());
            // Clear of the focus ring.
            to_window.unwrap_or_default() * card.rect.left_bottom() + vec2(0.0, 8.0)
        }
        Some(_) | None => return,
    };
    let id = Id::unique("codemason_session_map_tip");
    card_surface(ctx, id, tip, anchor, palette, false, |ui| {
        if !tasks.is_empty() {
            card_divider(ui, palette);
            task_list(ui, palette, tasks);
        }
    });
}

/// List `tasks` with their states, in as many columns as the window's height
/// asks for.
fn task_list(ui: &mut egui::Ui, palette: &Palette, tasks: &[SpecTaskRow]) {
    let room = ui.ctx().content_rect().height() - TIP_ROOM;
    let rows = ((room / TASK_ROW) as usize).max(4);
    let width = if tasks.len() > rows {
        ui.spacing().tooltip_width * 0.75
    } else {
        ui.available_width()
    };
    let ink = rgb(palette.m3.on_surface);
    let muted = rgb(palette.m3.on_surface_variant);
    ui.horizontal_top(|ui| {
        for column in tasks.chunks(rows) {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for task in column {
                    let text = format!("{} {}", task.id, one_line(&task.title));
                    let state = task.state.label();
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(width, TASK_ROW - 2.0), Sense::hover());
                    let name = format!("{text}: {state}");
                    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &name));
                    let small = FontId::proportional(text_size::SMALL);
                    let tone = match task.state {
                        SpecTaskState::Done => muted,
                        SpecTaskState::Current | SpecTaskState::Pending => ink,
                    };
                    let state = ui.painter().text(
                        rect.right_center(),
                        Align2::RIGHT_CENTER,
                        state,
                        small.clone(),
                        muted,
                    );
                    let room = state.left() - 8.0 - rect.left();
                    let text = elided_galley(ui, &text, small, tone, room);
                    let at = rect.left_center() - vec2(0.0, text.size().y / 2.0);
                    ui.painter().galley(at, text, tone);
                }
            });
        }
    });
}
