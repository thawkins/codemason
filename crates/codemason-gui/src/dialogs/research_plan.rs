//! The plan review dialog of a `--review-plan` research run (gap G5).
//!
//! While `App::research_plan` holds a plan, a Material dialog shows the run's
//! topic and its proposed search queries as an editable list: each query is
//! a field with a remove button, and a last field adds one. [`START_RESEARCH`] searches the queries as edited;
//! [`CANCEL_RUN`] stops the run. The run waits until one is pressed (or
//! `/research plan approve|cancel <name>` is typed), and approves the plan as
//! proposed when nobody answers within the review timeout.
//!
//! Dependencies: `codemason-app-core` (the pending plan and the decision),
//! `egui`, and this crate's Material dialog, editable list and buttons.

use codemason_app_core::app::App;

use crate::material::button::{ButtonKind, button};
use crate::material::dialog::{dialog_actions, dialog_body, dialog_frame, dialog_headline};
use crate::material::editable::editable_lines;
use crate::metrics::space;
use crate::palette::palette_for;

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
        return false;
    };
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
                egui::Id::unique("codemason_research_plan_queries")
                    .with((&plan.project, &plan.name)),
                QUERIES_LABEL,
                ADD_QUERY,
                &mut plan.queries,
                QUERIES_HEIGHT,
            );
            ui.add_space(space::LG);
            dialog_actions(ui, |ui| {
                if button(ui, &palette, ButtonKind::Filled, None, START_RESEARCH).clicked() {
                    decision = Some(true);
                }
                if button(ui, &palette, ButtonKind::Text, None, CANCEL_RUN).clicked() {
                    decision = Some(false);
                }
            });
        });
    modal
        .response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Dialog, true, PLAN_TITLE));
    // Keep the edits for the next frame; a decision clears the plan.
    app.research_plan = Some(plan);
    if let Some(approve) = decision {
        app.research_plan_from_dialog(approve);
    }
    true
}
