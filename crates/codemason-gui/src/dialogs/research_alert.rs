//! The change alert of a scheduled research update
//! (`App::research_alert`, set when `/research schedule`'s run finds changed
//! findings).
//!
//! A Material snackbar at the bottom centre of the window, like the run-cost
//! banner: it names the item and what changed, and its [`VIEW_CHANGES`] action
//! opens the written `CHANGES-<date>.md`, or a tracker's newsletter, in the
//! research viewer. It waits while the run-cost banner is up, because both use
//! the same place on screen, and stays until it is acted on or dismissed.
//!
//! Dependencies: `codemason-app-core`, `egui`, and this crate's Material
//! feedback.

use codemason_app_core::app::App;

use crate::material::feedback::snackbar;
use crate::palette::palette_for;

/// Accessible label of the alert.
pub const ALERT_LABEL: &str = "Research update";

/// The action that opens the change summary.
pub const VIEW_CHANGES: &str = "View changes";

/// Draw the alert while the App has one.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App holding the alert.
///
/// # Returns
///
/// `true` while the alert is shown.
pub fn show(ctx: &egui::Context, app: &mut App) -> bool {
    if app.session.run_cost_banner.is_some() {
        return false;
    }
    let Some(alert) = app.research_alert.clone() else {
        return false;
    };
    let palette = palette_for(app, ctx);
    let opened = snackbar(
        ctx,
        &palette,
        egui::Id::unique("codemason_research_alert"),
        ALERT_LABEL,
        &alert.message(),
        Some(VIEW_CHANGES),
    );
    if opened {
        app.research_alert = None;
        if let Some(path) = &alert.changes_path {
            app.research_open_deck_from_menu(&alert.name, path);
        }
    }
    true
}
