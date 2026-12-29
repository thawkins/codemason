//! The `Agent > Setup > Reviews` dialog: whether new pull requests start with
//! Auto-fix on, the provider/model reviews run on and the Auto-Review switch
//! (spec `prreview` FR-001, FR-008, FR-012, FR-019).
//!
//! One Material card holds the settings:
//!
//! - an **Enable Autofix for PRs** checkbox (`vcs.autofix.default_on`, on by
//!   default): whether a pull request a session creates starts with Auto-fix on.
//!   It changes neither reviews nor what `/autofix on` does;
//! - the **Review model** the dialog's picker chose, shown as `provider/model`
//!   or "Same as main model (`<main model>`)" when left undefined (FR-019), with
//!   a **Choose model...** button that opens the provider setup flow's provider
//!   and model pickers (the same pickers `/model` uses) and a **Use main model**
//!   button that clears the choice. Picking a model does not change the
//!   session's model: [`App::start_review_model_pick`] marks the flow as a
//!   review-model pick, the chosen [`codemason_config::ReviewModelRef`] is left in
//!   `App::review_model_pick_result`, and the dialog copies it into its draft;
//!   a stored choice that is no longer configured stays shown so opening the
//!   dialog does not lose it;
//! - an **Auto-Review** checkbox (`vcs.review.enabled`), the switch that makes
//!   a pull request be reviewed as soon as it is opened (FR-012). It is the
//!   same setting `/review on` and `/review off` write.
//!
//! Save writes the snapshot through
//! [`App::save_review_settings`](codemason_app_core::app::App::save_review_settings),
//! which edits the user-global `codemason.json` and leaves every key the dialog
//! does not own alone. A refusal (an unreadable file, a failed write) stays in
//! the dialog with its reason rather than closing it and losing the edits.
//! Cancel, the headline's close and Esc close without writing.
//!
//! Whether it is open and the draft are GUI state (egui memory), not App state:
//! no other frontend draws this dialog. It is one of the overlays
//! [`crate::dialogs::overlay_open`] reports: while it is up the shell sends no
//! keys to the App, so the form's own controls get the typing. An app-core
//! modal drawn over it owns the keyboard instead, so the dialog is not drawn
//! while one is up ([`crate::dialogs::locks_prompt`]).
//!
//! Dependencies: `codemason-app-core` (the App and its settings snapshot),
//! `codemason-config` (the model reference type), `egui`, and this crate's
//! Material components and palette.

use codemason_app_core::app::{App, ReviewSettings};
use egui::Id;

use crate::dialogs::{locks_prompt, material_hint, material_modal_closable, saved_in};
use crate::material::button::{ButtonKind, button};
use crate::material::card::{CardKind, card_frame};
use crate::material::checkbox::checkbox_row;
use crate::material::dialog::{dialog_actions, dialog_error};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// Title of the dialog, also its accessible name.
pub const TITLE: &str = "Reviews";

/// The button that stores the draft.
pub const SAVE: &str = "Save";

/// The button that closes the dialog without storing it.
pub const CANCEL: &str = "Cancel";

/// The accessible name (and hover text) of the dialog's close ("X") button.
pub const CLOSE: &str = "Close";

/// The label of the checkbox that turns Auto-fix on for new pull requests.
pub const AUTOFIX: &str = "Enable Autofix for PRs";

/// The supporting line under the Auto-fix checkbox: what the switch does.
pub const AUTOFIX_SUPPORT: &str = "Turn Auto-fix on for each pull request a session creates. \
     /autofix on and off still work for each session";

/// The accessible label of the review-model section.
pub const MODEL_LABEL: &str = "Review model";

/// The button that opens the provider and model pickers for the review model.
pub const CHOOSE_MODEL: &str = "Choose model...";

/// The button that leaves the review model undefined, using the main model.
pub const USE_MAIN_MODEL: &str = "Use main model";

/// The label of the Auto-Review checkbox.
pub const AUTO_REVIEW: &str = "Auto-Review";

/// The supporting line under the Auto-Review checkbox: what the switch does.
pub const AUTO_REVIEW_SUPPORT: &str =
    "Review each pull request as soon as it is opened (the same switch as /review on and off)";

/// Width of the dialog, in points.
const WIDTH: f32 = 520.0;

/// What the dialog holds while it is open.
#[derive(Debug, Clone)]
struct State {
    /// The settings as they were read, which [`State::draft`] is compared
    /// against to know whether there is anything to save.
    original: ReviewSettings,
    /// The settings being edited.
    draft: ReviewSettings,
    /// Whether the snapshot could be read, so the controls can be edited and
    /// saved. A failed read leaves the dialog read-only and names its reason.
    editable: bool,
    /// What the last read or save refused with, shown above the card.
    error: Option<String>,
}

impl State {
    /// Whether the draft differs from what the config file holds.
    fn is_dirty(&self) -> bool {
        self.draft != self.original
    }
}

/// The egui memory slot of the dialog's state; present while it is open.
fn state_id() -> Id {
    Id::unique("codemason_reviews_dialog")
}

/// Open the dialog on `settings`.
///
/// The settings are passed in rather than read here so that a caller decides
/// which config the snapshot came from: the window reads its session's
/// ([`App::review_settings`](codemason_app_core::app::App::review_settings)), a
/// test hands over one it built.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `settings` - the settings the draft starts as, which Save is compared
///   against to know whether anything changed.
pub fn open(ctx: &egui::Context, settings: ReviewSettings) {
    ctx.data_mut(|d| {
        d.insert_temp(
            state_id(),
            State {
                original: settings.clone(),
                draft: settings,
                editable: true,
                error: None,
            },
        );
    });
}

/// Open the dialog on the settings `app` would save.
///
/// The read is fallible, and its failure is shown rather than hidden: the
/// dialog opens read-only with the reason and Save disabled, because a
/// snapshot it fell back to could not be written over the file safely.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose settings file is read.
pub fn open_for_app(ctx: &egui::Context, app: &App) {
    match app.review_settings() {
        Ok(settings) => open(ctx, settings),
        Err(reason) => {
            let empty = ReviewSettings {
                enabled: false,
                autofix_default: true,
                model: None,
                models: Vec::new(),
                main_model: None,
            };
            ctx.data_mut(|d| {
                d.insert_temp(
                    state_id(),
                    State {
                        original: empty.clone(),
                        draft: empty,
                        editable: false,
                        error: Some(format!(
                            "{reason}. Nothing can be edited or saved until the file \
                             reads again; close this and open it once it does."
                        )),
                    },
                );
            });
        }
    }
}

/// Whether the dialog is open.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<State>(state_id())).is_some()
}

/// The model the draft names: the stored `provider/model`, or the main model
/// when the choice is left undefined.
fn model_label(settings: &ReviewSettings) -> String {
    match settings.model.as_ref() {
        Some(chosen) => format!("{}/{}", chosen.provider_id, chosen.model_id),
        None => match settings.main_model.as_deref() {
            Some(main) => format!("Same as main model ({main})"),
            None => "Same as main model".to_string(),
        },
    }
}

/// Draw the dialog while it is open.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App the draft is saved through.
/// * `palette` - the colours.
///
/// # Returns
///
/// `true` while the dialog is open (it reports `false` on the frame that closes
/// it).
pub fn show(ctx: &egui::Context, app: &mut App, palette: &Palette) -> bool {
    let Some(mut state) = ctx.data(|d| d.get_temp::<State>(state_id())) else {
        return false;
    };
    // A modal of the App's own drawn over this one owns the keyboard: it is on
    // top, so it is drawn in place of this dialog rather than sharing the frame
    // with it, and the draft waits in the context until it closes.
    if locks_prompt(app) {
        return true;
    }
    // The provider and model pickers ran over this dialog; take the model they
    // chose into the draft so Save writes it and Cancel still drops it.
    if let Some(chosen) = app.take_review_model_pick_result() {
        state.draft.model = Some(chosen);
    }
    let mut save = false;
    let mut cancel = false;
    let mut pick_model = false;
    let (modal, headline_closed) = material_modal_closable(
        ctx,
        palette,
        "codemason_reviews_modal",
        TITLE,
        WIDTH,
        CLOSE,
        |ui| {
            material_hint(
                ui,
                palette,
                &format!(
                    "Choose the provider and model reviews run on. Left undefined, reviews run \
                     on the main agent's model. Settings are saved in {}.",
                    saved_in()
                ),
            );
            ui.add_space(space::MD);
            if let Some(error) = state.error.as_deref() {
                dialog_error(ui, palette, error);
            }
            let State {
                draft, editable, ..
            } = &mut state;
            card_frame(CardKind::Outlined, palette).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add_enabled_ui(*editable, |ui| {
                    if checkbox_row(ui, palette, draft.autofix_default, AUTOFIX, AUTOFIX_SUPPORT)
                        .clicked()
                    {
                        draft.autofix_default = !draft.autofix_default;
                    }
                    ui.add_space(space::MD);
                    ui.label(
                        egui::RichText::new(MODEL_LABEL)
                            .size(text_size::BODY)
                            .strong()
                            .color(rgb(palette.m3.on_surface)),
                    );
                    ui.label(
                        egui::RichText::new(model_label(draft))
                            .size(text_size::BODY)
                            .color(rgb(palette.m3.on_surface_variant)),
                    );
                    ui.add_space(space::SM);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = space::SM;
                        if button(ui, palette, ButtonKind::Outlined, None, CHOOSE_MODEL).clicked() {
                            pick_model = true;
                        }
                        let can_use_main = draft.model.is_some();
                        if ui
                            .add_enabled_ui(can_use_main, |ui| {
                                button(ui, palette, ButtonKind::Text, None, USE_MAIN_MODEL)
                            })
                            .inner
                            .clicked()
                        {
                            draft.model = None;
                        }
                    });
                    ui.add_space(space::MD);
                    if checkbox_row(ui, palette, draft.enabled, AUTO_REVIEW, AUTO_REVIEW_SUPPORT)
                        .clicked()
                    {
                        draft.enabled = !draft.enabled;
                    }
                });
                ui.add_space(space::SM);
                let (model, source) = match draft.model.as_ref() {
                    Some(chosen) => (
                        format!("{}/{}", chosen.provider_id, chosen.model_id),
                        "set in vcs.review.model",
                    ),
                    None => match draft.main_model.as_deref() {
                        Some(main) => (main.to_string(), "the main model"),
                        None => ("(none)".to_string(), "no model is selected"),
                    },
                };
                ui.label(
                    egui::RichText::new(format!("Reviews run on {model} ({source})."))
                        .size(text_size::SMALL)
                        .color(rgb(palette.m3.on_surface_variant)),
                );
            });
            ui.add_space(space::LG);
            let ready = state.editable && state.is_dirty();
            dialog_actions(ui, |ui| {
                save = ui
                    .add_enabled_ui(ready, |ui| {
                        button(ui, palette, ButtonKind::Filled, None, SAVE)
                    })
                    .inner
                    .clicked();
                cancel = button(ui, palette, ButtonKind::Text, None, CANCEL).clicked();
            });
        },
    );
    let dismissed = headline_closed || modal.should_close();
    if pick_model {
        app.start_review_model_pick();
    } else if save {
        match app.save_review_settings(&state.draft) {
            Ok(()) => {
                ctx.data_mut(|d| d.remove::<State>(state_id()));
                return false;
            }
            Err(message) => state.error = Some(message),
        }
    } else if cancel || dismissed {
        ctx.data_mut(|d| d.remove::<State>(state_id()));
        return false;
    }
    ctx.data_mut(|d| d.insert_temp(state_id(), state));
    true
}
