//! The permission card: a pending permission request drawn in the transcript of the
//! session that asked, after the message it arrived after.
//!
//! It shows what the request will do, the way the permission dialog did: who asked
//! (a sub-agent or a workflow step), the full command or the file changes when there
//! is a preview, and the agent's note for the call. Its three answers, Allow, Deny
//! and Allow always, are returned to the caller, which sends each to the request the
//! card belongs to. While the answer delay has not passed the answers are disabled,
//! so a click on a request that has just been drawn cannot answer it.
//!
//! The Workflow tab covers the transcript, so it draws the same card over its own
//! content ([`front_ui`]).
//!
//! Dependencies: `codemason-app-core` for the preview and details, `codemason-agent`
//! for the decision type, and the Material button, card, literal and dialog-action helpers.

use std::time::Duration;

use codemason_agent::permission::PermissionDecision;
use codemason_app_core::app::App;
use codemason_app_core::message_blocks::{PermissionDetails, TranscriptBlock};
use codemason_app_core::permission_preview::PermissionPreview;
use egui::RichText;

use crate::dialogs::material_hint;
use crate::dialogs::permission::{
    ALLOW, ALLOW_ALWAYS, CHANGES_LABEL, COMMAND_LABEL, DENY, HINT, PERMISSION_TITLE,
};
use crate::material::button::{ButtonKind, button};
use crate::material::card::{CardKind, card_frame};
use crate::material::dialog::dialog_actions_wrapped;
use crate::material::literal::literal;
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// One pending permission request as the card draws it.
#[derive(Clone, Copy)]
pub struct Pending<'a> {
    /// The permission being asked for.
    pub permission: &'a str,
    /// The first pattern of the request: what the call will do.
    pub detail: &'a str,
    /// Who asked, the note of the call and the preview of its change or command.
    pub details: &'a PermissionDetails,
    /// Whether the answer delay has passed, so the answers may be chosen.
    pub answerable: bool,
}

/// Draw the permission card and return the answer the person chose, if any.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the card fills its available width.
/// * `palette` - the colours of the current theme.
/// * `pending` - the request the card shows.
///
/// # Returns
///
/// The decision the person chose this frame, or `None` when they chose nothing.
pub fn pending_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    pending: Pending<'_>,
) -> Option<PermissionDecision> {
    let mut decision = None;
    card_frame(CardKind::Outlined, palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(
            RichText::new(PERMISSION_TITLE)
                .size(text_size::SMALL)
                .color(rgb(palette.m3.on_surface_variant))
                .strong(),
        );
        ui.add_space(space::XS);
        ui.label(format!("Permission: {}", pending.permission));
        if let Some(agent) = &pending.details.subagent {
            material_hint(ui, palette, &format!("Asked by sub-agent {agent}"));
        }
        if let Some(step) = &pending.details.workflow_step {
            material_hint(ui, palette, &format!("Asked by workflow {step}"));
        }
        preview(ui, palette, pending);
        material_hint(ui, palette, &countdown(pending.details.remaining_secs));
        if pending.details.queued > 1 {
            material_hint(ui, palette, &format!("{} queued", pending.details.queued));
        }
        ui.add_space(space::MD);
        // Allow is the confirming action, so it is drawn rightmost.
        dialog_actions_wrapped(ui, |ui| {
            if !pending.answerable {
                ui.disable();
            }
            if button(ui, palette, ButtonKind::Filled, None, ALLOW).clicked() {
                decision = Some(PermissionDecision::Once);
            }
            if button(ui, palette, ButtonKind::Tonal, None, ALLOW_ALWAYS).clicked() {
                decision = Some(PermissionDecision::Always);
            }
            if button(ui, palette, ButtonKind::Text, None, DENY).clicked() {
                decision = Some(PermissionDecision::Deny);
            }
        });
        material_hint(ui, palette, HINT);
    });
    // The countdown changes every second; disabled buttons wake sooner.
    ui.ctx().request_repaint_after(if pending.answerable {
        Duration::from_secs(1)
    } else {
        Duration::from_millis(100)
    });
    decision
}

/// Draw the card of the front permission request of the current session, if it has one,
/// and answer the request with what the person chooses.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the card fills its available width.
/// * `app` - the App whose current session may wait for a permission.
/// * `palette` - the colours of the current theme.
pub fn front_ui(ui: &mut egui::Ui, app: &mut App, palette: &Palette) {
    let queue = &app.session.permission_queue;
    let Some(request) = queue.front() else {
        return;
    };
    let block = TranscriptBlock::permission(request, &app.cwd_path, queue.len());
    let TranscriptBlock::Permission {
        request_id,
        permission,
        detail,
        details,
    } = &block
    else {
        return;
    };
    // It is drawn from this frame on, so its answer delay starts here.
    app.note_permission_front();
    let pending = Pending {
        permission,
        detail,
        details,
        answerable: app.permission_answerable(),
    };
    if let Some(decision) = pending_ui(ui, palette, pending)
        && app.answer_permission_request(request_id, decision)
    {
        ui.ctx().request_repaint();
    }
}

/// Answer the front permission request of the current session with a key of [`HINT`], and
/// take those keys out of the input. A key that is held down answers nothing, nor does one
/// that comes after another key in the same frame, which can be the leader of a sequence.
///
/// # Arguments
///
/// * `ctx` - the context of the window that shows the card.
/// * `app` - the App whose current session may wait for a permission.
pub(crate) fn take_keys(ctx: &egui::Context, app: &mut App) {
    let Some(request) = app.session.permission_queue.front() else {
        return;
    };
    let id = request.id.clone();
    let mut decision = None;
    let mut is_after_other = false;
    ctx.input_mut(|input| {
        input.events.retain(|event| match event {
            _ if is_after_other => true,
            egui::Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } => {
                let meant = match key {
                    egui::Key::Y if modifiers.is_none() => PermissionDecision::Once,
                    egui::Key::A if modifiers.is_none() => PermissionDecision::Always,
                    egui::Key::N if modifiers.is_none() => PermissionDecision::Deny,
                    _ => {
                        is_after_other = true;
                        return true;
                    }
                };
                if !repeat {
                    decision.get_or_insert(meant);
                }
                false
            }
            egui::Event::Text(text) => !matches!(text.as_str(), "y" | "a" | "n"),
            _ => true,
        });
    });
    if let Some(decision) = decision
        && app.answer_permission_request(&id, decision)
    {
        ctx.request_repaint();
    }
}

/// The TUI's countdown text: `(m:ss remaining)`, or `(EXPIRED)`.
fn countdown(remaining_secs: u64) -> String {
    if remaining_secs == 0 {
        "(EXPIRED)".to_string()
    } else {
        format!(
            "({}:{:02} remaining)",
            remaining_secs / 60,
            remaining_secs % 60
        )
    }
}

/// Draw the preview of the call: its file changes, or its full command, with the
/// note under it. Hidden characters of a command are written out: what is allowed must
/// read as what runs. They are gone from the note already. A call with no preview shows its detail instead, which holds
/// the note already.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours of the current theme.
/// * `pending` - the request whose preview is drawn.
fn preview(ui: &mut egui::Ui, palette: &Palette, pending: Pending<'_>) {
    // A long diff, command or target scrolls, so the answers stay in view. The pane counts,
    // which can be much lower than the window.
    let max_height = ui.clip_rect().height() * 0.4;
    match &pending.details.preview {
        Some(PermissionPreview::Diffs(diffs)) => {
            ui.label(CHANGES_LABEL);
            egui::ScrollArea::both()
                .id_salt("permission_changes")
                .max_height(max_height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for diff in diffs {
                        crate::panels::diff::full_diff_ui(ui, diff, palette);
                    }
                });
        }
        Some(PermissionPreview::Command(command)) => {
            ui.label(COMMAND_LABEL);
            egui::ScrollArea::vertical()
                .id_salt("permission_command")
                .max_height(max_height)
                .show(ui, |ui| literal(ui, palette, command));
        }
        None => {
            ui.label("Details:");
            egui::ScrollArea::vertical()
                .id_salt("permission_details")
                .max_height(max_height)
                .show(ui, |ui| literal(ui, palette, pending.detail));
            return;
        }
    }
    if let Some(note) = &pending.details.note {
        ui.add(egui::Label::new(note).wrap());
    }
}
