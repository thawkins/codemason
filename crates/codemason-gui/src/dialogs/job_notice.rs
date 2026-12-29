//! The notice that a workflow run of a scheduled job waits for an approval
//! ([`App::job_notice`]).
//!
//! A Material snackbar in the main window, whichever project that shows. [`SHOW_RUN`]
//! brings the run up in the Workflow tab, where a person answers it, and [`DISMISS`]
//! puts the notice away. Nothing here answers the approval, nor quotes its text.
//!
//! It comes up by itself, so it takes neither the keyboard nor the place of anything a
//! person works with: it is above the prompt, and waits while a dialog, a menu of the
//! prompt or another snackbar is shown. Its buttons are reached with Tab.
//!
//! Dependencies: `codemason-app-core`, `egui`, and this crate's Material feedback.

use std::time::Duration;

use codemason_app_core::app::App;
use egui::{FontId, Id, Key, Rect};

use super::research_review::GRACE_SECS;
use crate::material::feedback::{SNACKBAR_MARGIN, snackbar_with_actions};
use crate::metrics::text_size;
use crate::palette::palette_for;
use crate::panels::prompt::{has_menu, prompt_id};
use crate::panels::workflow_tab::keyboard::waits_for_keyboard;
use crate::written_out::written_out;

/// Accessible label of the notice.
pub const NOTICE_LABEL: &str = "Job approval";

/// The action that shows the run in the Workflow tab.
pub const SHOW_RUN: &str = "Show run";

/// The action that puts the notice away.
pub const DISMISS: &str = "Dismiss";

/// What was pressed.
#[derive(Clone, Copy)]
enum Action {
    ShowRun,
    Dismiss,
}

/// The notice that was on screen last. It is kept while something else is in its place.
#[derive(Clone, Copy)]
struct Shown {
    /// Which one it is.
    id: Id,
    /// When it came up, in the time of egui.
    since: f64,
    /// Whether one of its buttons has the keyboard.
    has_focus: bool,
    /// What was pressed, while the key for it is still held.
    pressed: Option<Action>,
}

/// Where [`Shown`] is kept.
fn shown_id() -> Id {
    Id::unique("codemason_job_notice_shown")
}

/// Where the place of the Prompt pane is kept.
fn prompt_pane_id() -> Id {
    Id::unique("codemason_job_notice_prompt")
}

/// Remember where the Prompt pane of the main window is drawn in this frame.
pub(crate) fn keep_clear_of(ctx: &egui::Context, pane: Rect) {
    ctx.data_mut(|data| data.insert_temp(prompt_pane_id(), Some(pane)));
}

/// The lower edge of the notice: above the Prompt pane, or at the bottom of the window
/// if that pane is not there or the user has put it at the top.
fn bottom_edge(ctx: &egui::Context) -> f32 {
    let window = ctx.content_rect();
    let pane = ctx.data_mut(|data| data.remove_temp::<Option<Rect>>(prompt_pane_id()));
    let above = pane
        .flatten()
        .filter(|it| it.top() - window.top() > window.bottom() - it.bottom());
    above.map_or(window.bottom(), |it| it.top()) - SNACKBAR_MARGIN
}

/// Draw the notice while the App has one and nothing else is in its place.
///
/// # Arguments
///
/// * `ctx` - the frame's context, of the main window.
/// * `app` - the App holding the notice.
/// * `has_notice` - whether another notice is on screen.
///
/// # Returns
///
/// `true` while the notice is shown.
pub fn show(ctx: &egui::Context, app: &mut App, has_notice: bool) -> bool {
    let bottom = bottom_edge(ctx);
    // `Show run` does nothing while a dialog waits for an answer.
    let is_covered = super::is_in_front(ctx, app) || super::blocks_panel_windows(ctx, app);
    let is_free = !has_notice && !is_covered && !has_menu(ctx, app);
    let Some(notice) = app.job_notice().filter(|_| is_free).cloned() else {
        close(ctx, is_covered);
        return false;
    };
    let id = Id::unique((
        "codemason_job_notice",
        &notice.run_id,
        &notice.step,
        notice.attempt,
    ));
    let time = ctx.input(|i| i.time);
    let before = ctx.data(|data| data.get_temp::<Shown>(shown_id()));
    // Another one took its place.
    if before.is_some_and(|shown| shown.id != id) && !close(ctx, false) {
        return false;
    }
    let mut shown = before.filter(|shown| shown.id == id).unwrap_or(Shown {
        id,
        since: time,
        has_focus: false,
        pressed: None,
    });
    let palette = palette_for(app, ctx);
    let font = FontId::proportional(text_size::BODY);
    let text = written_out(ctx, &font, &notice.message());
    let actions = [Action::ShowRun, Action::Dismiss];
    let labels = actions.map(|action| match action {
        Action::ShowRun => SHOW_RUN,
        Action::Dismiss => DISMISS,
    });
    // A click just after it came up was meant for what was there before. One that only
    // comes back is known, so its time goes on while it is not drawn.
    let wait = shown.since + GRACE_SECS - time;
    if wait > 0.0 {
        ctx.request_repaint_after(Duration::from_secs_f64(wait));
    }
    let actions_shown = (&labels[..], wait <= 0.0);
    let buttons = snackbar_with_actions(
        ctx,
        &palette,
        id,
        NOTICE_LABEL,
        &text,
        bottom,
        actions_shown,
    );
    shown.has_focus = buttons.iter().any(egui::Response::has_focus);
    if let Some(at) = buttons.iter().position(egui::Response::clicked) {
        shown.pressed = Some(actions[at]);
    }
    ctx.data_mut(|data| data.insert_temp(shown_id(), shown));
    // A held key repeats: it would go on in the prompt or in what `Show run` opens.
    if let Some(action) = shown.pressed.filter(|_| !is_key_held(ctx)) {
        if matches!(action, Action::ShowRun) {
            app.request_run_reveal(&notice.run_id);
        }
        app.dismiss_job_notice();
        close(ctx, false);
        ctx.request_repaint();
    }
    true
}

/// Whether a key is held that presses a button.
pub(super) fn is_key_held(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.key_down(Key::Enter) || i.key_down(Key::Space))
}

/// Take the notice off the screen. If one of its buttons had the keyboard, the prompt gets
/// it, or the Workflow tab, which takes it back itself; a dialog in front keeps it, and
/// gives it back when it closes. Not while the key is held that pressed the button.
///
/// Returns whether that is done.
fn close(ctx: &egui::Context, is_covered: bool) -> bool {
    let Some(mut shown) = ctx.data(|data| data.get_temp::<Shown>(shown_id())) else {
        return true;
    };
    if shown.has_focus && !is_covered {
        if is_key_held(ctx) {
            return false;
        }
        if !waits_for_keyboard(ctx) {
            let prompt = prompt_id(ctx);
            ctx.memory_mut(|m| m.request_focus(prompt));
        }
    }
    shown.has_focus = false;
    shown.pressed = None;
    ctx.data_mut(|data| data.insert_temp(shown_id(), shown));
    true
}
