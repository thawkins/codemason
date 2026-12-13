//! The plan review dialog of a `--review-plan` research run (gap G5).
//!
//! While `App::research_plan` holds a plan, a Material dialog shows the run's
//! topic and its proposed search queries in an editable text area, one query
//! per line. [`START_RESEARCH`] searches the queries as edited;
//! [`CANCEL_RUN`] stops the run. The run waits until one is pressed (or
//! `/research plan approve|cancel <name>` is typed), and approves the plan as
//! proposed when nobody answers within the review timeout.
//!
//! Dependencies: `codemason-app-core` (the pending plan and the decision),
//! `egui`, and this crate's Material dialog, text field and buttons.

use codemason_app_core::app::App;

use crate::material::button::{ButtonKind, button};
use crate::material::dialog::{dialog_actions, dialog_body, dialog_frame, dialog_headline};
use crate::material::text_field::outlined_text_area;
use crate::metrics::space;
use crate::palette::palette_for;

/// The dialog's headline, and its accessible name.
pub const PLAN_TITLE: &str = "Review the research plan";

/// The queries field's label.
pub const QUERIES_LABEL: &str = "Search queries, one per line";

/// The button that starts the search.
pub const START_RESEARCH: &str = "Start research";

/// The button that stops the run.
pub const CANCEL_RUN: &str = "Cancel run";

/// The dialog's width, in points.
const WIDTH: f32 = 560.0;

/// The queries field's height, in points.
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
            outlined_text_area(
                ui,
                &palette,
                egui::Id::unique("codemason_research_plan_queries"),
                QUERIES_LABEL,
                &mut plan.queries,
                QUERIES_HEIGHT,
                Some("Edit, add or remove queries; an empty list searches the plan as proposed"),
                false,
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
