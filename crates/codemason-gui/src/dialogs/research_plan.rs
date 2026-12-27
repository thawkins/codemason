//! The plan review dialog of a `--review-plan` research run (gap G5).
//!
//! While `App::research_plan` holds a plan, a Material dialog shows the run's
//! topic and its proposed search queries as an editable list: each query is
//! a field with a remove button, and a last field adds one. [`START_RESEARCH`] searches the queries as edited;
//! [`CANCEL_RUN`] stops the run. The run waits until one is pressed (or
//! `/research plan approve|cancel <name>` is typed), and approves the plan as
//! proposed when nobody answers within the review timeout. A plan that has just
//! appeared takes no answer for a moment, as the screen of
//! [`research_review`](super::research_review) does: the next plan opens where
//! the last one was, and the second press of a double click is not for it.
//!
//! Dependencies: `codemason-app-core` (the pending plan and the decision),
//! `egui`, and this crate's Material dialog, editable list and buttons.

use std::time::Duration;

use codemason_app_core::app::App;

use super::research_review::{GRACE_SECS, shield};
use crate::material::button::{ButtonKind, button};
use crate::material::dialog::{dialog_actions, dialog_body, dialog_frame, dialog_headline};
use crate::material::editable::editable_lines;
use crate::metrics::space;
use crate::palette::palette_for;
use crate::panels::prompt::prompt_id;

/// The dialog's headline, and its accessible name.
pub const PLAN_TITLE: &str = "Review the research plan";

/// The label of each query row: row `n` is `"Search query n"`.
pub const QUERIES_LABEL: &str = "Search query";

/// The label of the field that adds a query.
pub const ADD_QUERY: &str = "Add a search query";

/// The button that starts the search.
pub const START_RESEARCH: &str = "Start research";

/// The button that stops the run.
pub const CANCEL_RUN: &str = "Cancel run";

/// The dialog's width, in points.
const WIDTH: f32 = 560.0;

/// The tallest the query list grows before it scrolls, in points.
const QUERIES_HEIGHT: f32 = 200.0;

/// The plan on screen, and since when.
#[derive(Clone)]
struct Shown {
    /// Its project folder and item name.
    key: (String, String),
    /// The time of the frame that first showed it.
    since: f64,
}

/// Where the plan on screen is kept.
fn shown_id() -> egui::Id {
    egui::Id::unique("codemason_research_plan_shown")
}

/// Whether the dialog is on screen, so that the keys are its own.
///
/// # Arguments
///
/// * `ctx` - the frame's context, whose memory holds the dialog's state.
///
/// # Returns
///
/// `true` from the frame that first draws it until the last plan is answered
/// and the key that did it is released.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    ctx.data(|data| data.get_temp::<Shown>(shown_id()))
        .is_some()
}

/// Forget the plan on screen and give the keyboard back to the prompt, unless
/// the Workflow tab had it before and takes it back itself.
///
/// Not while the key that pressed a button is held: it repeats, and Enter would
/// send the draft.
fn close(ctx: &egui::Context) {
    let is_held = ctx.input(|i| i.key_down(egui::Key::Enter) || i.key_down(egui::Key::Space));
    if is_held || !is_open(ctx) {
        return;
    }
    ctx.data_mut(|data| data.remove::<Shown>(shown_id()));
    if !crate::panels::workflow_tab::keyboard::waits_for_keyboard(ctx) {
        let prompt = prompt_id(ctx);
        ctx.memory_mut(|m| m.request_focus(prompt));
    }
    ctx.request_repaint();
}

/// Draw the dialog while a plan waits for review.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App holding the plan.
///
/// # Returns
///
/// `true` while the dialog is shown.
pub fn show(ctx: &egui::Context, app: &mut App) -> bool {
    let Some(mut plan) = app.research_plan.clone() else {
        close(ctx);
        return false;
    };
    let key = (plan.project.clone(), plan.name.clone());
    let time = ctx.input(|i| i.time);
    let since = match ctx.data(|data| data.get_temp::<Shown>(shown_id())) {
        Some(shown) if shown.key == key => shown.since,
        _ => {
            let key = key.clone();
            ctx.data_mut(|data| data.insert_temp(shown_id(), Shown { key, since: time }));
            // What is typed now is not for the draft behind the dialog.
            let prompt = prompt_id(ctx);
            ctx.memory_mut(|m| m.surrender_focus(prompt));
            time
        }
    };
    let ready = time - since >= GRACE_SECS;
    let palette = palette_for(app, ctx);
    let mut decision = None;
    let modal = egui::Modal::new(egui::Id::unique("codemason_research_plan_modal"))
        .frame(dialog_frame(&palette))
        .show(ctx, |ui| {
            ui.set_width(WIDTH);
            dialog_headline(ui, &palette, PLAN_TITLE);
            dialog_body(
                ui,
                &palette,
                &format!(
                    "'{}' is about to search the web for: {}",
                    plan.name, plan.topic
                ),
            );
            ui.add_space(space::MD);
            dialog_body(
                ui,
                &palette,
                "Edit, add or remove queries; an empty list searches the plan as proposed.",
            );
            ui.add_space(space::SM);
            editable_lines(
                ui,
                &palette,
                // Its own for each plan: what is typed in the list is kept
                // under the id, and must not go to the next plan's run.
                egui::Id::unique("codemason_research_plan_queries").with(&key),
                QUERIES_LABEL,
                ADD_QUERY,
                &mut plan.queries,
                QUERIES_HEIGHT,
            );
            ui.add_space(space::LG);
            // Buttons of its own for each plan, so that the next one does not
            // take over the keyboard focus, and with it an Enter that is held.
            ui.push_id(&key, |ui| {
                dialog_actions(ui, |ui| {
                    if button(ui, &palette, ButtonKind::Filled, None, START_RESEARCH).clicked() {
                        decision = Some(true);
                    }
                    if button(ui, &palette, ButtonKind::Text, None, CANCEL_RUN).clicked() {
                        decision = Some(false);
                    }
                });
            });
        });
    modal
        .response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Dialog, true, PLAN_TITLE));
    // Keep the edits for the next frame; a decision clears the plan.
    app.research_plan = Some(plan);
    if !ready {
        shield(ctx, ctx.content_rect());
        ctx.request_repaint_after(Duration::from_secs_f64(since + GRACE_SECS - time));
    } else if let Some(approve) = decision {
        app.research_plan_from_dialog(approve);
        if app.research_plan.is_none() {
            close(ctx);
        }
    }
    true
}
